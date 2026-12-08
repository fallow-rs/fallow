# Drift contract

Fallow reports one analysis through several commands and several surfaces. The
rules below say which results must agree. A result that breaks a rule is drift.

The drift harness in `crates/cli/tests/drift/` generates small projects and
checks the rules that have the status "checked by the harness". A rule with the
status "pending" breaks on `main` today. The change that fixes it also adds it
to the harness, as the test that failed before the fix.

## Terms

- **Surface**: one way to get a result. The harness drives four surfaces:
  - the CLI binary with `--format json`. I7 also reads the exit code of the
    human format,
  - the `fallow-mcp` server over stdio JSON-RPC, on the typed path (in-process
    `fallow_api`) and on the CLI-fallback path (a `fallow` subprocess),
  - `fallow_api` in-process. It stands in for the Node bindings, which call
    the same functions. The Node test `crates/napi/test.mjs` checks the
    marshaling of the Node bindings: it compares the finding keys of
    `detectDeadCode`, `detectDuplication` and `computeHealth` with the CLI
    `dead-code`, `dupes` and `health` output, without a scope and with one
    workspace.
  - the `fallow-lsp` server over stdio, one editor session per case with the
    initialization options of the VS Code extension. I15 reads the counts of
    its `fallow/analysisComplete` notification. The harness does not compare
    the published diagnostics yet.
- **Finding key**: the identity of one finding. It is the tuple (issue kind,
  root-relative path, symbol or package name, line). The harness compares key
  sets, not presentation fields such as `actions`, columns, or prose.
- **Volatile field**: a field that changes between two runs of the same
  analysis. `canonical_report` in `crates/cli/tests/common/mod.rs` removes
  them before a comparison:
  - `elapsed_ms` and `head_sha`, at any depth (`VOLATILE_REPORT_FIELDS`),
  - `_meta.telemetry.analysis_run_id`.

The harness builds keys with one normalizer per envelope shape
(`crates/cli/tests/drift/keys.rs`):

| Envelope | Issue kind | Path | Symbol | Line |
|---|---|---|---|---|
| Dead code | The array name, for example `unused_exports` | `path`, or `files` joined with ` -> `. A package cycle joins the sorted `path` values of its `edges`. A boundary violation joins `from_path` and `to_path`. A duplicate export joins the sorted `path` values of its `locations` | The first present field from `export_name`, `package_name`, `member_name`, `name`, `specifier`, `entry_name`, `catalog_name`, `parameter_name`, `callee`, `rule_id`. With `parent_name`, the key is `parent_name.symbol`. A package cycle joins `packages`, a boundary violation joins `from_zone`, `to_zone` and `import_specifier`, and a policy violation joins `pack`, `rule_id` and `matched` | `line`, min `locations[].line`, or 0 |
| Dupes | `code-duplication`, one key for each clone group | The instance files joined with ` -> ` | Each instance as `file:start-end` | The first start line |
| Health | `complexity`, one key for each entry in `findings` | `path` | Function `name` | `line` |
| Combined | The three sections above | | | |
| Audit | The three sections above, split into introduced and inherited | | | |

An MCP result goes through the normalizer of the envelope in its text content.

The keys are sets, so the harness does not compare the order of an array. The
generator also writes one duplicated function, so a project has one clone
family at most and no family order to compare. Unit tests guard the order of
the duplication arrays instead. `DuplicationReport::sort` sets the order, and
`group_into_families` builds the families in the same order. So a filter that
rebuilds the families keeps the order, and every scope filter and the baseline
filter also sort the report through `duplicates::refresh_scoped_report`. The
tests are in `crates/engine/src/changed_files.rs`,
`crates/engine/src/baseline/mod.rs` and
`crates/engine/src/duplication_detector/families.rs`.

## Invariants

| ID | Rule | Status |
|---|---|---|
| I1 | `check` output equals `dead-code` output | Checked by the harness |
| I2 | Finding sets are equal on every surface | Checked by the harness |
| I3 | Each section of bare `fallow` equals its standalone command | Checked by the harness |
| I4 | Audit attribution covers the head findings in changed files | Checked by the harness |
| I5 | Audit gives the same result on every surface | Checked by the harness |
| I6 | A suppression or a baseline entry never adds a finding | Checked by the harness |
| I7 | Every machine envelope carries the verdict of the human run | Checked by the harness |
| I8 | Scope flags narrow the same way on every command and surface | Checked by the harness |
| I9 | The `--performance` work counters do not depend on the thread count or the command alias | Checked by the harness |
| I10 | Every dead-code finding has a `finding_id` that is unique in the run and equal on every surface | Checked by the harness |
| I11 | A finding-id query gives the same findings and the same answer on every surface | Checked by the harness |
| I12 | Every security finding has a `finding_id` that is unique in the run and equal on every surface | Checked by the harness |
| I13 | A `--group` selector and a `--trend-from` baseline give the same groups and group trend status on every surface | Checked by the harness |
| I14 | `architecture` reports the findings of `dead-code` with the five structure flags, under its own `kind` | Checked by the harness |
| I15 | The language server counts each category as the CLI run of the VS Code sidebar does | Checked by the harness |
| I16 | Edit-only in-memory audit base replay equals worktree audit | Checked by the harness |

### I1: `check` is an alias of `dead-code`

- **Statement**: `fallow check` and `fallow dead-code` with the same flags give
  byte-identical JSON and the same exit code.
- **Surfaces**: CLI.
- **Comparison**: the full JSON report, after the volatile fields are removed.
- **Designed exceptions**: the volatile fields.
- **Status**: checked by the harness.

### I2: surface equality

- **Statement**: for the same project and flags, the dead-code, dupes and
  health finding sets are equal on the CLI, on MCP (typed path and
  CLI-fallback path) and on `fallow_api` in-process.
- **Surfaces**: CLI `dead-code`, `dupes` and `health`; MCP `analyze`,
  `find_dupes` and `check_health`; `fallow_api::run_dead_code`,
  `run_duplication` and `run_health`. A separate case compares CLI
  `architecture`, MCP `check_architecture` (typed path, and the CLI path
  through a `baseline` with no entries) and `fallow_api::run_architecture`,
  and also compares their finding ids. Fixed controls also compare `flags`,
  `suppressions`, `decision-surface` and `fix --dry-run` across their
  available surfaces.
- **Comparison**: finding keys.
- **Designed exceptions**: health compares only `findings`. The other health
  sections (file scores, hotspots, targets) are not finding sets.
- **Status**: checked by the harness.

### I3: combined composition

- **Statement**: each section of bare `fallow` equals the standalone command
  with the same flags and baselines.
- **Surfaces**: CLI bare `fallow` against `dead-code`, `dupes`, `health` and
  `fallow_api::run_combined`.
  Bare `fallow` loads the baselines with `--baseline`, `--dupes-baseline` and
  `--health-baseline`, the names `audit` uses.
- **Comparison**: finding keys for each section. The harness compares each
  project twice: without baselines, and with a partial baseline of each
  analysis (the same partial files as I6).
- **Positive control**: on the fixed project, a full baseline of each
  analysis empties the matching section of bare `fallow`, and each section
  still equals its standalone command.
- **Designed exceptions**: none.
- **Status**: checked by the harness.

### I4: audit attribution

- **Statement**: the introduced findings plus the inherited findings of
  `audit` equal the head findings in the changed files. A finding is
  introduced when its key is absent at the base commit, after the base keys
  follow renames. Dependency findings are in scope only when the manifest
  changed.
- **Surfaces**: CLI `audit`.
- **Comparison**: finding keys, split by attribution. The harness builds the
  expected split without the audit code:
  - The head findings are the keys of `dead-code`, `dupes` and `health` on
    the head commit. A key is in scope when one of its paths is a changed
    file: a file whose content differs from the base commit, or a new path.
    A dependency finding has its manifest as its path.
  - The base findings are the keys of the same commands on a copy of the
    base commit. Their paths follow the renames of the head commit.
  - A rename counts only when git detects it (`git diff --find-renames`,
    default similarity threshold), so an edit that drops the similarity below
    the threshold makes a delete plus an add.
  - A head key is introduced when no base key has the same identity: the
    kind, the paths and the symbol, without line numbers. A clone group has
    the line counts of its instances in its identity in place of its symbol,
    because its symbol holds line ranges. The audit key of a clone group
    holds its size, so a clone that grows with added lines is a new clone
    group.
  - A clone group with a new identity is inherited when none of its
    instances holds an added line of the diff against the base commit. This
    models the clone-group demotion of `new-only` (#2164): the change did not
    write the duplicated text.
  - A clone group with a new identity is inherited when it is an edit of a
    base clone group: each copy maps through the diff into a different copy
    of one base group, at the same relative place, and grows by fewer lines
    than the `duplicates.minLines` of the case config. The base group may
    have more copies. This is the `inherited-edited` grade of a clone region
    (#4968), and the harness calls the same check as the audit
    (`fallow_api::audit_run::edits_base_clone`). The audit grades clone
    regions, but it sets the `introduced` flag of each clone group from the
    group alone, so the harness compares each group.
- **Positive control**: on a fixed project whose head commit renames a file
  with an unused export and adds a dependency to the manifest, the expected
  split holds the moved export and the old dependency as inherited and the new
  dependency as introduced, and the audit matches it. Git detects the rename
  of the control. The same project
  without the manifest change has no dependency finding in the audit.
- **Clone control**: one added line in each copy of a clone, and a one-line
  edit in each copy after a delete, are inherited. A clone that changes
  shape only because a deleted file took an import away is inherited.
- **Designed exceptions**: none.
- **Status**: checked by the harness.

### I5: audit surfaces

- **Statement**: CLI `audit`, MCP `audit` and `fallow_api::run_audit` give the
  same introduced set, the same inherited set and the same verdict.
- **Surfaces**: CLI, MCP (typed path), `fallow_api` in-process. The MCP
  server of this check has `FALLOW_BIN` set to a file that does not exist, so
  a CLI fallback cannot answer the call.
- **Comparison**: finding keys, split by attribution, and the verdict.
- **Positive control**: the fixed project of the I4 control, on all three
  surfaces, with and without the manifest change. Without the manifest
  change, no surface reports a dependency finding.
- **Designed exceptions**: none. All three surfaces run one implementation,
  `fallow_api::audit_run`. Each surface only supplies the runners of the three
  analyses and the base checkout.
- **Status**: checked by the harness.

### I6: suppression and baseline monotonicity

- **Statement**: adding a suppression comment or a baseline entry never adds a
  finding, on any command.
- **Surfaces**: CLI `dead-code`, `dupes`, `health` and bare `fallow` for
  suppression comments; CLI `dead-code`, `dupes` and `health` for baselines.
  For a dead-code baseline, `fallow_api::run_dead_code_with_baseline` must
  also give the same keys as the CLI with the partial baseline. Both read the
  file with `fallow_engine::baseline::apply_dead_code_baseline`.
- **Comparison**: finding keys. The harness renders each project twice. One
  copy has the suppression comments, the other has plain comments on the same
  lines, so no finding moves to another line. For baselines, the harness saves
  a baseline, keeps a part of its entries, and checks that the full baseline
  reports a subset of the partial baseline, which reports a subset of no
  baseline.
- **Positive control**: on a fixed project, each finding with a suppression
  comment disappears from `dead-code`, `dupes`, `health` and bare `fallow`, and
  a full baseline removes every finding of each analysis. Without this control,
  a run that ignores comments and baselines passes every subset check.
- **Finding ids**: a dead-code finding that stays in the report keeps its
  `finding_id`. The harness compares the ids of the findings with the same key
  in these pairs of runs:
  - with suppression comments and with plain comments,
  - with the partial baseline and without a baseline,
  - with the full baseline and with the partial baseline.

  The CLI and `fallow_api` with the partial baseline give the same findings
  with the same ids.
- **Designed exceptions**: `stale_suppressions` findings. They report the
  suppression comment itself when it matches nothing.
- **Status**: checked by the harness.

### I7: verdict in every envelope

- **Statement**: every machine envelope carries a verdict in `gate_outcomes`,
  and that verdict equals the verdict of the human run. The exit code follows
  the documented rule for each command.
- **Surfaces**: CLI `dead-code`, `architecture`, `dupes`, `health`,
  `security`, `audit` and bare `fallow`, in JSON and in the human format.
  `dead-code`, `architecture`, `dupes`, `health` and bare `fallow` also in
  grouped JSON (`--group-by directory`).
  MCP `analyze`, `find_dupes` and `check_health` on the CLI-fallback path.
  Each case also arms gates beyond the default rules:
  - `security --gate new --changed-since` against the base commit,
  - `dead-code` and bare `fallow` with `--fail-on-regression` against a
    regression baseline. The baseline holds the counts of the head commit,
    or zero counts, so the gate passes in some cases and fails in others.
  - bare `fallow --fail-on-issues`, which enforces every failing entry.
- **Comparison**: the stated verdict of `gate_outcomes` and the exit codes.
  A run fails when an entry has `status: "fail"`. The machine run fails when
  such an entry is also `enforced`. A failed gate exits 1, except
  `security --gate`, which exits 8.
  - Standalone commands: the JSON exit code, the grouped JSON exit code and
    the human exit code all equal the code of the enforced entries that fail.
  - Bare `fallow`: the JSON runs exit with the code of the enforced entries
    that fail, and the human run exits 1 exactly when an entry has
    `status: "fail"`.
  - Bare `fallow --fail-on-issues`: every failing entry is enforced. The
    JSON exit code, the grouped JSON exit code and the human exit code all
    equal the code of the enforced entries that fail.
  - MCP: the CLI-fallback result states the same verdict as the CLI run.
- **Positive control**:
  - On the fixed project, bare `fallow --format json` states a failing
    verdict and exits 0, and the human run exits 1. With
    `--fail-on-issues`, the same JSON run states an enforced failure and
    exits 1.
  - Each armed gate fails on a fixed project, and the exit code follows:
    `--fail-on-regression` against zero counts and `--fail-on-stale-baseline`
    against a baseline with stale entries exit 1 on `dead-code` and on bare
    `fallow --format json`. `security --gate new` on a head commit that adds
    a sink exits 8.
  - A fixed project with a `.fallowrc.json` runs every I7 command. An
    `overrides` entry for `package.json` sets the severity of an unused
    dependency override, and `dead-code --changed-since` and both audit gates
    reach the verdict that the override sets. The same project holds a
    duplicate export that only `ignoreFindings` files hold after
    `--changed-since`, and every surface hides it (I8). The generator writes no
    config file, so only this project reaches per-file severity.
- **Designed exceptions**:
  - Bare `fallow` in a machine format exits 0 when it has findings, unless
    `--fail-on-issues` or `--ci` is set. Without these flags, its entries
    report `enforced: false`, except `regression`, `stale-baseline`,
    `baseline-growth`, `type-aware-require` and `parse-error`. With one of
    these flags, `error-severity-findings`, `health-findings`,
    `duplication-threshold` and `duplication-findings` are also enforced,
    and every output format exits 1 when one of them fails.
    Without the flags, the difference between the machine formats and the
    human, `compact` and `markdown` runs is a compatibility rule. The bare
    run printed its machine formats without an exit rule from its first
    release. #2642 and #2810 kept that rule and moved the verdict into
    `gate_outcomes`, where the GitHub Action and the GitLab template read it
    and fail the job themselves.
  - `dupes` has no default exit rule. Its envelope carries `gate_outcomes`
    only when a gate armed, and an absent object means that the run passed.
    `--fail-on-issues` and `--ci` arm `duplication-findings`.
  - `fallow_api` and the MCP typed path run no CLI gate and publish no
    `gate_outcomes`, so the harness compares verdicts only across the CLI and
    the MCP tools that return the CLI envelope.
  - A stale-baseline verdict that `--fail-on-stale-baseline` did not arm has
    `status: "fail"` and does not fail the human run. The generated cases run
    I7 without baselines. The positive control arms the gate.
  - The harness cannot make the type-aware pass incomplete, so it does not
    arm `type-aware-require`. Unit tests in `crates/cli/src/gates.rs` pin that
    entry against the exit code.
  - SARIF and CodeClimate have no place for a verdict.
- **Status**: checked by the harness.

### I8: scope flags

- **Statement**: `--changed-since`, `--diff-file`, `--workspace`,
  `--changed-workspaces`, `--production`, combined scopes and
  `workspaces.changedSince` narrow the same way on every command and every
  surface.
- **Surfaces**: the surfaces of I2. MCP `check_changed` takes the place of
  `analyze` when the run has `--changed-since`. `--diff-file` and
  `--changed-workspaces` compare the CLI and `fallow_api`.
- **Comparison**: for each scope flag and each analysis:
  - the finding keys are equal on every surface,
  - the scoped run holds no key that the run without the flag lacks
    (`--changed-since`, `--diff-file`, `--workspace` and
    `--changed-workspaces`),
  - every key touches the scope: a changed file, or a path in the selected
    workspace package.
  - for dead code, every surface gives the same findings with the same
    `finding_id` (I10), and a finding of the scoped run has the id of the same
    finding in the run without the flag (for narrowing scopes).
- **Designed exceptions**:
  - `--changed-since` and `--diff-file` keep dependency-level findings (for
    example `unused_dependencies`) whatever changed. Whether a dependency is
    unused is a fact about the whole graph, not about one file.
  - A clone group is in scope when one of its instances is in scope.
  - MCP `find_dupes` has no `production` parameter, so the harness does not
    compare MCP for dupes with `--production`.
  - `--production` can add findings, so it has only the equality check.
- **Positive controls**:
  - On a fixed workspace project, one clone group has an instance in `pkg-a`
    and an instance in `pkg-b`. With `--workspace pkg-a`, every surface keeps
    the whole group.
  - On a fixed workspace project with `workspaces.changedSince` on `pkg-a`,
    every surface hides unchanged findings in `pkg-a`, keeps changed findings
    and `pkg-b` findings, matches LSP counts (I15), and restores all findings
    with `--no-package-baselines`.
- **Status**: checked by the harness. The scope filters have one
  implementation each in `fallow-engine`: `dead_code::apply_scope`,
  `duplicates::apply_scope` and the diff filters in `diff_scope`. The CLI and
  `fallow_api` call them. The three dead-code scope filters share one
  visitor, `retain_in_scope` in `crates/engine/src/result_scope.rs`, and each
  scope is a `ResultScope` type.

### I9: work counters are deterministic

- **Statement**: the `counters` object of `--performance` is the same for
  `dead-code` with one thread, `dead-code` with four threads and `check` with
  four threads on the same project.
- **Surfaces**: CLI `dead-code` and `check`, with `--performance --no-cache`.
- **Comparison**: the full `counters` object, with exact equality. The
  dead-code findings of the three runs also have the same `finding_id`
  values.
- **Designed exceptions**: none. The millisecond fields are not compared,
  because they change from run to run.
- **Status**: checked by the harness. The exact values for three pinned
  fixtures are in `performance_counters_are_exact_on_pinned_fixtures` in
  `crates/cli/tests/integration/check_tests.rs`.

### I10: finding ids

- **Statement**: every dead-code finding carries a `finding_id` that starts
  with `dc1:`. No two findings of one run share an id. For the same project
  and flags, each finding has the same id on the CLI, on MCP (typed path and
  CLI-fallback path) and on `fallow_api` in-process.
- **Surfaces**: CLI `dead-code`, MCP `analyze`, `fallow_api::run_dead_code`.
  The Node test `crates/napi/test.mjs` compares the ids of `detectDeadCode`
  with the CLI on its parity fixture.
- **Comparison**: the list of (finding key, `finding_id`) pairs of each
  surface, with exact equality. A list and not a set, so a duplicate id stays
  visible.
- **Positive control**: the fixed project of I6 has more than one dead-code
  finding, and the CLI and `fallow_api` give each one an id. Without this
  control, a generator that makes no dead-code finding passes I10 without a
  real check.
  The generator imports only inside one package, so it never makes a
  package cycle. A second fixed project has two workspace packages that
  import each other. Every surface reports its `package_cycles` finding with
  the same `dc1:package-cycle:` id, without a scope and with `--workspace`,
  and the scoped run keeps the id of the unscoped run.
- **Designed exceptions**: a finding that is absent from a scoped run, or from
  a run with other config, is not resolved. Its state is unknown in that run.
  I6, I8 and I9 compare ids only for the findings that both runs report.
  Each run of such a pair must first pass the I10 run check, so two runs
  without ids do not agree.
- **Status**: checked by the harness inside
  `i2_finding_sets_agree_across_surfaces`, plus the fixed controls.
  `run_engine_owned_dead_code_pipeline` in `crates/engine/src/session.rs`
  stamps the ids once, before the filters. Every surface reaches dead-code
  results through that pipeline.

### I11: finding-id queries

- **Statement**: a dead-code run with a finding-id filter reports exactly the
  requested findings that the full run reports, and every surface gives the
  same `finding_id_query` object.
- **Surfaces**: CLI `dead-code --finding-id`, MCP `analyze` with
  `finding_ids` (typed path and CLI-fallback path), and
  `fallow_api::run_dead_code` with `DeadCodeOptions::finding_ids`.
- **Comparison**: the query asks for every other id of the full CLI run plus
  one well-formed id that no project reports. The sorted ids in each envelope
  must equal the requested ids that the full run reports. The
  `finding_id_query` objects must be equal, `analysis_fingerprint` included.
- **Designed exceptions**: none.
- **Status**: checked by the harness.

### I12: security finding ids

- **Statement**: every security finding carries a `finding_id` of 16
  lowercase hex digits. No two findings of one run share an id. For the same
  project and config, each security finding has the same id on the CLI, on MCP
  and on `fallow_api` in-process.
- **Surfaces**: CLI `security`, MCP `security_candidates` (this tool always
  runs the CLI, so it has no typed path), and `fallow_api::run_dead_code`
  with a config that turns the security rules on. The programmatic envelope
  does not serialize security findings, so the harness reads the typed
  results and makes the paths root-relative.
- **Comparison**: the list of (rule, path, line, column, `finding_id`) entries
  of each surface, with exact equality.
- **Positive control**: the generator writes no security sink. A fixed project
  has a config that turns both security rules on, and four sinks in two files.
  Two of the sinks are on one line. `i12_control_security_ids_agree_on_cli_and_api`
  runs without the MCP binary.
- **Designed exceptions**: none. The id contains the line and column, so it
  changes when code above the finding moves. This is the security id scheme,
  not drift.
- **Status**: checked by the harness. `run_engine_owned_dead_code_pipeline` in
  `crates/engine/src/session.rs` stamps the ids once, directly after
  detection, with `fallow_security::stamp_security_finding_ids`. The LSP reads
  the same results and sets `Diagnostic.data.findingId`. A unit test in
  `crates/lsp/src/tests.rs` pins that value to the CLI id.

### I13: group selector and group trend

- **Statement**: for the same project, `health --group-by directory` with a
  `--group` selector and a `--trend-from` snapshot keeps the same groups, echoes
  the same `group_filter`, records the same `group-filter` request
  `scope_size`, and gives each group the same `trend_status`,
  `severity_critical_count` and `hotspot_count` on the CLI and on MCP.
- **Surfaces**: CLI `health`, and MCP `check_health` with `group_by`, `group`
  and `trend_from`. Both parameters force the CLI path, so MCP has no typed
  path here. `fallow_api` has no group selector.
- **Comparison**: the projected group fields of each envelope, with exact
  equality. The selected group must have `trend_status: compared`.
- **Designed exceptions**: a generated project without any group skips the
  check.
- **Status**: checked by the harness.

### I14: `architecture` selects the dead-code structure findings

- **Statement**: `fallow architecture` and `fallow dead-code --circular-deps
  --re-export-cycles --package-cycles --boundary-violations
  --policy-violations` give the same exit code, finding keys, finding ids,
  `gate_outcomes` and report body. The root `kind` is `architecture` on one
  side and `dead-code` on the other, and the same holds with `--group-by
  directory` (`architecture-grouped` and `dead-code-grouped`).
- **Surfaces**: CLI, flat and grouped JSON.
- **Comparison**: the full JSON report, after the volatile fields and the
  root members that name the command (`kind`, `schema_version`, `_meta`,
  `next_steps`) are removed. The root `kind` of each side is asserted.
- **Designed exceptions**: the volatile fields and the members that name the
  command.
- **Status**: checked by the harness.

### I15: language server counts

- **Statement**: for the same project and the same editor settings, each
  count field of the `fallow/analysisComplete` notification of `fallow-lsp`
  equals the length of the matching array of the bare CLI run that the
  VS Code sidebar starts (`fallow --format json --skip health`). The status
  bar shows the first count and the sidebar shows the second, so a difference
  is a visible difference of two totals in the editor.
- **Surfaces**: `fallow-lsp` over stdio, and the CLI.
- **Comparison**: the count of each category. A field counts the array of the
  same name in snake case. `boundaryViolations` counts the three boundary
  arrays, and `cloneGroups` counts `dupes.clone_groups`. A non-empty CLI array
  that no field counts fails the check, so a new category must get a field.
  The `enforced` fields (`enforcedPropDrillingChains`,
  `enforcedThinWrappers`, `enforcedDuplicatePropShapes`) count only the
  findings of their component array at `error` severity, as `total_issues`
  does.
- **Designed exceptions**: `deprecated_exports_in_use`. The editor has no
  surface for it, and the extension does not count it in its total.
- **Controls**: a project with one private type leak, with type-aware
  analysis from the config, from the editor setting (`--type-aware` on the
  CLI side), with the rule explicitly off, and without type-aware analysis.
  The harness has no type-aware companion, so both surfaces keep the
  syntactic candidates. A second control runs the `thin-wrapper` fixture at
  `error` and at `warn` severity.
- **Status**: checked by the harness.

### I16: edit-only in-memory audit base replay

- **Statement**: on edit-only diffs of JS/TS source files, CLI `audit`
  (which replays modified base files in memory without checking out a git
  worktree) reports the same introduced findings, inherited findings and
  verdict as `fallow_api::run_audit` and MCP `audit` (which check out the
  base commit in a worktree).
- **Surfaces**: CLI `audit`, MCP `audit` (typed path) and
  `fallow_api::run_audit`.
- **Comparison**: finding keys, split by attribution, and the verdict
  (`crates/cli/tests/drift/in_memory_audit.rs`). The harness isolates the
  CLI temporary directory for each case and verifies that CLI `audit` creates
  no reusable base worktree snapshot, proving the in-memory replay ran.
- **Positive control**: a fixed edit-only diff that toggles an import,
  appends an unused export, edits a duplicated block and raises function
  complexity yields both introduced and inherited findings across dead code,
  duplication and complexity. All three surfaces agree, CLI `audit` creates no
  worktree snapshot, and a companion diff with an added file proves the
  snapshot detector catches worktree fallback.
- **Designed exceptions**: none.
- **Status**: checked by the harness.

## How the harness works

The generator (`crates/cli/tests/drift/model.rs`) is a proptest strategy for a
small project:

- TypeScript files with used and unused exports, value exports and type
  exports, and imports between files,
- `package.json` dependencies, used and unused, in `dependencies` and
  `devDependencies`,
- inline suppression comments (`// fallow-ignore-next-line <kind>` and
  `// fallow-ignore-file unused-file`),
- a duplicated function and a function above the complexity thresholds,
- an optional npm workspaces layout with two packages,
- a base commit and a head commit. The diff adds, edits, renames (`git mv`)
  and deletes files, and can add an unused dependency to a manifest.

Invariants that never inspect git history materialize only the head commit
files with an empty `.git` boundary marker instead of running git. Projects
that run git remove their own reusable audit snapshot entries on drop. I7 runs
as three parallel test shards (standalone and MCP, combined and regression,
and git gates), and I8 runs as two parallel test shards (static scopes and
git-changed scopes), so multi-core runners finish without a long single-core
tail.

The generator writes no config file. The fixed projects of the positive
controls in `crates/cli/tests/drift/controls.rs` and
`crates/cli/tests/drift/main.rs` cover config: `overrides`, `ignoreFindings`,
`baselines`, `workspaces.changedSince`, `boundaries`, `bannedDependencies`
and `audit` options.

The runners are in `crates/cli/tests/drift/surfaces.rs`. The MCP runner starts
the `fallow-mcp` binary next to the `fallow` binary, with `FALLOW_BIN` set to
the CLI under test. To force the CLI-fallback path, it passes `save_baseline`.
Each analysis tool sends a baseline parameter to the CLI, and saving a baseline
does not change the findings of the run. The runner then checks that the
baseline file exists, which proves that the fallback path ran. The LSP runner
in `crates/cli/tests/drift/lsp.rs` starts the `fallow-lsp` binary next to the
`fallow` binary for each case, opens one source file, and reads the first
`fallow/analysisComplete` notification. It writes the cache of the session to
the scratch directory of the case.

The runners remove `FALLOW_*` variables from each child process, so a developer
shell cannot change one surface and not the others.

## Budgets and CI

| Setting | Default | Meaning |
|---|---|---|
| `FALLOW_DRIFT_CASES` | A small fixed count | Cases for each invariant |
| `FALLOW_DRIFT_SEED` | A fixed seed | A number, or `random` |

- The `drift` job in `.github/workflows/ci.yml` runs the harness with the fixed
  seed on each pull request that changes `crates/**`. It blocks the merge.
- The `drift-full` job in `.github/workflows/release-validation.yml` runs a
  large case count with a random seed. Release validation gates publication
  and also runs every week.

The harness needs the `fallow-mcp` and `fallow-lsp` binaries. When a binary
is missing, the harness fails with the build command. It never skips the MCP
or the LSP surface. `cargo test -p fallow-cli` does not rebuild these
binaries. When a source file of a binary is newer than the binary, the harness
fails with the same build command.

```bash
cargo build -p fallow-cli -p fallow-mcp -p fallow-lsp --bin fallow-mcp --bin fallow-lsp --test drift
cargo test -p fallow-cli --test drift -- --include-ignored
```

Build the packages in one invocation. `fallow-cli` and its test target turn
on more dependency features than `fallow-mcp` does. A separate
`cargo build -p fallow-mcp` resolves a smaller feature set, so the test step
compiles a second copy of most of the dependency tree.

The invariant tests are marked `#[ignore]`, because a workspace-wide
`cargo test` does not build `fallow-mcp` or `fallow-lsp`. The `drift` CI job and the
release validation job run them with `--include-ignored`.

## Reproduce a failure

A failure message gives the seed, the case count, the shrunk project with its
files, and the difference between the two key sets.

1. Build the binaries:
   `cargo build -p fallow-cli -p fallow-mcp -p fallow-lsp --bin fallow-mcp --bin fallow-lsp --test drift`.
   A local run needs this step again after each change outside `crates/cli`.
2. Run the failing test with the same seed and case count:

   ```bash
   FALLOW_DRIFT_SEED=<seed> FALLOW_DRIFT_CASES=<cases> \
     cargo test -p fallow-cli --test drift <test name> -- --include-ignored
   ```

3. Proptest writes the failing case to
   `crates/cli/tests/drift/drift.proptest-regressions`. Commit that line with
   the fix. The harness replays each saved case before it generates new cases.

## Add a command

An analysis subcommand reaches many surfaces. The table in
`crates/types/src/command_surfaces.rs` is the list of them, and tests read it
on each surface, so a new command that misses one fails a test:

1. Add a `COMMAND_ENVELOPES` row with the JSON `kind`, the grouped kind, the
   `report --from` status, the MCP tool (or the reason there is none), whether
   the drift harness compares its verdict, and whether the CI integrations run
   it. A visible subcommand that
   writes no analysis report goes in `COMMANDS_WITHOUT_ANALYSIS_ENVELOPE` with
   its reason. `every_visible_subcommand_is_classified_for_its_machine_contract`
   in `crates/cli/src/lib.rs` fails until the command is in one list.
2. Add the `FallowOutput` variant and the `FALLOW_OUTPUT_VARIANTS` row, then
   run `npm run generate:contracts`.
   `every_command_envelope_kind_is_a_schema_kind` and
   `fallow_output_tags_match_the_kind_table` in `schema_emit.rs` check both.
3. For a row that renders, route the kind in `cli_report.rs` and in every
   saved renderer, and add a parity case to `PARITY_CASES` in
   `report_parity_tests.rs`. `report_from_follows_the_command_envelope_table`
   and `every_report_from_command_has_a_parity_case` check both. The parity
   test that `PARITY_CASES` names must run `fallow <command>`.
4. Add the MCP tool and its `MCP_TOOLS` row. `every_row_has_an_mcp_tool_or_a_reason`
   checks that the tool names `fallow <command>` as its CLI analogue.
5. Add a live `run_and_validate` case for each kind to
   `cli_json_documents_conform_to_output_schema` in `schema_conformance.rs`.
   The test records each validated kind and fails when a row kind has no
   case. `CONFORMANCE_EXEMPT_KINDS` names the kinds the suite cannot produce.
6. For a row with a verdict, add a `VERDICT_COMMANDS` entry in
   `crates/cli/tests/drift/main.rs`. `every_verdict_command_row_has_an_i7_case`
   checks it.
7. For a row with `CiIntegration::Routed`, add the command to the
   valid-command list in `action/scripts/analyze.sh`, `ci/gitlab-ci.yml` and
   `crates/cli/templates/ci/gitlab-ci.yml`, and route it in
   `action/scripts/summary.sh`, `annotate.sh` and the GitLab scripts.
   `ci_command_lists_follow_the_command_table` checks the valid-command lists
   and the summary routing. A command that CI does not run gets
   `CiIntegration::Omitted` with a reason.

The table does not cover the human output, the docs, the annotation and
comment routing of the CI scripts, or the companion repositories. Check those
by hand.

A command whose result reaches CI only as a side input of `fallow report` has
a row with `ReportFrom::Refused` and `CiIntegration::Omitted`, and each reason
names the side-input flag. The `mutation` row is the example: CI runs
`fallow mutation` through the `mutation` input and renders the report with
`fallow report --from <results> --mutation-report <file>`. Such a flag has no
live render, so it has no `PARITY_CASES` entry. Add it to `SAVED_ONLY_JOINS`
in `report_parity_tests.rs` with the name of its covering test.
`saved_only_joins_have_no_live_render_and_a_covering_test` checks that the
row refuses `report --from`, that `report --help` lists the flag, that the
covering test passes the flag, and that the live `dead-code`, `dupes` and
`audit` commands reject it.

## Add an invariant

1. Write the predicate in `crates/cli/tests/drift/invariants.rs`. It returns
   `Ok(())` or a readable difference.
2. When the invariant reads a new envelope shape, add a normalizer to
   `crates/cli/tests/drift/keys.rs`.
3. Add a test in `crates/cli/tests/drift/main.rs` that calls `run_invariant`.
4. Add a section to this document with the status "checked by the harness".
5. When the invariant fails on `main`, fix the drift in the same change. Do not
   add the invariant with an expected failure.
