# JSON Output Structure

These examples show selected fields. Read `protocol_version` and the integer
`schema_version` before you use the report. Select a row by its singular
`rule` in `findings`. Use `location` for its source and `details` for rule
data. The optional `attribution` field is reserved for change attribution.
Groups use the same rows. The `summary.by_rule` object gives counts.
A `dead-code` report has no summary count for cycles, boundaries or policy.
Run `fallow architecture` for those counts.

Read `gate_outcomes`, `request_outcomes`, `workspace_diagnostics` and
`baseline_staleness` at the root when present. A report with multiple
sections keys its baselines by section. Abstention flags are in `_meta`.

A `dead-code` report also has `analysis_coverage`. When `complete` is `false`,
`blind_spots` lists what the analysis did not see, and `pointer` names the
member with the detail. Read it before you trust an empty `findings` array.

## `dead-code` output

```json
{
  "kind": "dead-code",
  "protocol_version": 1,
  "schema_version": 1,
  "type_aware": { "enabled": false, "version": null },
  "version": "4.1.0",
  "elapsed_ms": 45,
  "total_findings": 1,
  "summary": { "total_findings": 1, "by_rule": { "unused-export": 1 } },
  "findings": [
    {
      "rule": "unused-export",
      "finding_id": "dc1:unused-export:9fd2d414a2a9e611",
      "severity": "error",
      "location": { "path": "src/utils.ts", "line": 42, "col": 7 },
      "actions": [],
      "details": { "path": "src/utils.ts", "export_name": "unusedFn", "line": 42, "col": 7 }
    }
  ]
}
```

For dependency findings, `used_in_workspaces` means the package is imported by another workspace even though the declaring workspace does not import it. Move the dependency to the consuming workspace instead of auto-removing it.

### `actions` Array

Every finding in `dead-code` JSON output includes an `actions` array with structured fix suggestions. Each action has:

| Field | Type | Required | Description |
|-------|------|----------|-------------|
| `type` | string | yes | Action type in kebab-case (for example `remove-export`, `delete-file`, `remove-dependency`, `move-dependency`, `suppress-line`, `add-to-config`) |
| `auto_fixable` | bool | yes | `true` if `fallow fix` handles this action automatically. Evaluated PER FINDING, not per action type: the same `type` may carry `true` on one finding and `false` on another when per-instance guards in the applier discriminate. Filter on this bool of each individual action, not on `type` alone. |
| `description` | string | yes | Human-readable description of the action |
| `comment` | string | no | Suppression comment text (on `suppress-line` actions) |
| `note` | string | no | Additional context on non-auto-fixable items |
| `config_key` | string | no | Config field to update (on `add-to-config` actions) |
| `value` | string \| array | no | Value to add to the config field (on `add-to-config` actions). Scalar for `ignoreDependencies`-style keys (e.g. `"lodash"`); array of `{ file, exports }` rule objects for `ignoreExports`. |
| `value_schema` | string | no | URL pointing at the JSON Schema fragment that describes `value` (on `add-to-config` actions). Agents that want to validate `value` before writing it into a user's config can fetch and apply the linked schema. |

Example:

```json
{
  "rule": "unused-export",
  "finding_id": "dc1:unused-export:4957c5e7cf9ff45e",
  "severity": "error",
  "location": { "path": "src/utils.ts", "line": 10, "col": 13 },
  "details": { "export_name": "helperFn" },
  "actions": [
    {
      "type": "remove-export",
      "auto_fixable": true,
      "description": "Remove the unused export from the public API"
    },
    {
      "type": "suppress-line",
      "auto_fixable": false,
      "description": "Suppress with an inline comment above the line",
      "comment": "// fallow-ignore-next-line unused-export"
    }
  ]
}
```

Dependency findings use `add-to-config` with `config_key` and `value`:

```json
{
  "rule": "unused-dependency",
  "severity": "error",
  "location": { "path": "package.json", "line": 5 },
  "details": { "package_name": "autoprefixer" },
  "actions": [
    {
      "type": "remove-dependency",
      "auto_fixable": true,
      "description": "Remove from package.json dependencies"
    },
    {
      "type": "add-to-config",
      "auto_fixable": false,
      "description": "Add to ignoreDependencies in fallow config",
      "config_key": "ignoreDependencies",
      "value": "autoprefixer",
      "value_schema": "https://raw.githubusercontent.com/fallow-rs/fallow/main/schema.json#/properties/ignoreDependencies/items"
    }
  ]
}
```

When a dependency action is `move-dependency`, `auto_fixable` is `false`; the package is imported from another workspace and needs a package.json ownership move rather than removal.

Per-instance `auto_fixable` flips today (the same action `type` flipping between findings):

- `remove-catalog-entry` (unused-catalog-entry): `true` only when `hardcoded_consumers` is empty; `false` otherwise (the applier skips the entry to avoid breaking `pnpm install`).
- `remove-dependency` vs `move-dependency` (dependency findings): primary action flips between `remove-dependency` (`true`) and `move-dependency` (`false`) on `used_in_workspaces`.
- `add-to-config` for `ignoreExports` (duplicate-export) is auto-fixable when Fallow can edit or create the project config safely. A config above the analysis root, a symlink outside the project or a monorepo subpackage without a config prevents the write. Use `--no-create-config` to prevent creation.
- `remove-export` (unused-export, unused-type) has `auto_fixable: false` and an explanatory `note` for unsupported declarations such as `export default <expression>` and `export * as name`. The [fix reference](fix.md) explains how to check for safety skips and module markers in a preview.
- `update-catalog-reference` (unresolved-catalog-reference): always `false` today; non-singleton on the wire so a future applier can promote it without a schema change.
- All `suppress-line` and `suppress-file` actions are uniformly `false`.

### Health `actions` array (CRAP findings)

Health findings (`fallow health` JSON output) include an `actions` array. Primary action selection is formula-aware: the rule first checks whether full coverage CAN bring CRAP under threshold (CRAP bottoms out at `cyclomatic` at 100% coverage, so `cyclomatic < maxCrap` means coverage is a viable remediation), then uses `coverage_tier` to choose the description.

| Condition | Primary action |
|-----------|----------------|
| `cyclomatic >= maxCrap` (coverage cannot remediate, regardless of tier) | `refactor-function` |
| `cyclomatic < maxCrap` and `coverage_tier=none` | `add-tests` ("start from scratch") |
| `cyclomatic < maxCrap` and `coverage_tier=partial` or `high` | `increase-coverage` ("targeted branch coverage") |
| Cyclomatic/cognitive triggered (no CRAP) | `refactor-function` |

The `coverage_tier` field is `"none"` (file not test-reachable / Istanbul 0%), `"partial"` (Istanbul `(0, 70)` / estimated 40%), or `"high"` (Istanbul `>= 70` / estimated 85%).

Each CRAP finding also carries a `coverage_source` discriminator: `"istanbul"` (direct fnMap match for this function, from an Istanbul map or from raw V8 coverage; `summary.coverage_input_format` names which), `"estimated"` (graph-based estimate evaluated against the finding's own file), or `"estimated_component_inherited"` (graph-based estimate inherited from an Angular component `.ts` reached via the inverse `templateUrl` edge). The report summary carries `coverage_source_consistency` (`"uniform"` or `"mixed"`) whenever emitted CRAP findings have source data; grouped health JSON also includes `groups[].coverage_source_consistency`. Synthetic `<template>` findings on Angular `.html` templates use the `estimated_component_inherited` source and include an `inherited_from` field with the project-relative path to the owning `.component.ts`. When the inherit path applies, the primary `increase-coverage` action targets that `.ts` file (description names the component path explicitly and includes a `target_path` field) so AI agents add component tests rather than scaffolding tests against a structurally untestable `.html` path. The human `fallow health` output renders `(inherited from <project-relative-path>.component.ts)` after the CRAP score on those rows (project-relative since fallow 2.78.0; was the bare basename before). This is the JIT-test fallback (Angular's runtime renders templates via `ɵɵconditional` / `ɵɵrepeaterCreate` calls; Istanbul never has `fnMap` entries keyed at `.html` paths). AOT-compiled coverage with source-map back-mapping is planned as a phase 2 follow-up; when it lands, `coverage_source` will gain a `"measured_aot_source_map"` variant.

When CRAP-only with cyclomatic count within `health.crapRefactorBand` of `maxCyclomatic` AND cognitive at or above `maxCognitive / 2`, a secondary `refactor-function` is appended. The default band is `5`; set it to `0` to only add the secondary refactor after cyclomatic reaches `maxCyclomatic`. The cognitive floor suppresses false positives on flat type-tag dispatchers and JSX render maps (high CC, near-zero cog). A single finding can carry multiple action types: e.g. a finding that exceeds both cyclomatic and CRAP at `coverage_tier=partial` gets `increase-coverage` AND `refactor-function`. Treat the first non-`suppress-line` action as primary.

The `refactor-function` text of a function asks for a function that is easier to read, not for a lower score. Add or confirm tests that pin the current behavior first. Do not extract a helper only to pass the threshold: a helper with one call site that takes many locals of the caller, or that writes to the state of the caller, is worse than the original. When a part is complex because the problem is complex, leave that part. The note of `add-tests` names `fallow health --coverage-gaps` and `fallow mutation` as the commands that find the gaps. The note of `increase-coverage` on a function names `fallow mutation` only, because tests already reach the function.

The `suppress-line` action is auto-omitted when `--baseline`/`--save-baseline` is set, OR when `health.suggestInlineSuppression: false` in config. The report root carries an `actions_meta: { suppression_hints_omitted: true, reason: "baseline-active" | "config-disabled" }` breadcrumb in that case.

### `baseline` and `baseline_staleness` Objects

With `--baseline`, a `dead-code` report has a `baseline` object. A combined report has it in the `dead_code` section. `entries` counts the findings in the file, and `matched` counts the entries that match a current finding:

```json
{
  "baseline": { "entries": 7, "matched": 6 }
}
```

`baseline_staleness` tells you if the baseline has old entries. In a combined report, it has one object for each analysis, for example `baseline_staleness.dead_code`.

## `duplication` output

```json
{
  "kind": "duplication",
  "protocol_version": 1,
  "schema_version": 1,
  "type_aware": { "enabled": false, "version": null },
  "version": "4.1.0",
  "elapsed_ms": 45,
  "summary": { "by_rule": { "code-duplication": 1 } },
  "near_clone_groups": [],
  "findings": [
    {
      "rule": "code-duplication",
      "finding_id": "dup:7433669c4e50b434",
      "severity": "warn",
      "location": { "path": "src/a.ts", "line": 10 },
      "actions": [],
      "details": {
        "fingerprint": "dup:7433669c4e50b434",
        "instances": [
          { "file": "src/a.ts", "start_line": 10, "end_line": 25 },
          { "file": "src/b.ts", "start_line": 40, "end_line": 55 }
        ],
        "token_count": 120,
        "line_count": 16
      }
    }
  ]
}
```

The `mirrored_directories` array lists directory pairs whose same-named files are mostly copies: at least 3 files with the same name in both directories, where duplicated code covers at least 80% of the code lines of each file. `shared_files` names these files, and `total_lines` gives their duplicated lines. A pair often marks a vendored copy, a build output or an old version next to the new one. Run `fallow explain mirrored-directory` for the full check.

## `fix` output (dry-run)

```json
{
  "kind": "fix",
  "protocol_version": 1,
  "schema_version": 1,
  "type_aware": { "enabled": false, "version": null },
  "dry_run": true,
  "plan": {
    "version": 1,
    "analysis_fingerprint": "af1:ebfb58600899045f",
    "policy_hash": "22958b16da63867c28b171634fb932fea49860a03b61aa6b7bce77d1130ac516",
    "finding_ids": [
      "dc1:unused-dependency:e2f217ff5a209568",
      "dc1:unused-export:9efdb65aac4f32e3"
    ],
    "files": [
      {
        "path": "package.json",
        "resolved_path": "package.json",
        "content_hash": "8a3c4f9b7e2d1a0c5b6e7f8a9d0c1b2a3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a8b",
        "result_hash": "1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b1c2d",
        "edits": [
          { "start": 48, "end": 73, "text": "" }
        ]
      },
      {
        "path": "src/utils.ts",
        "resolved_path": "src/utils.ts",
        "content_hash": "f419f0aefbc5e8012cf7440f87312993b9ee2275722e2a7b0e5edabc258e6332",
        "result_hash": "202e49b3b454a0d5892ea6e395a9c97676ab8b93408387ba953424599584cf02",
        "edits": [
          { "start": 29, "end": 62, "text": "const unusedFn = () => 2;\n" }
        ]
      }
    ]
  },
  "fixes": [
    { "type": "remove_export", "path": "src/utils.ts", "line": 2, "name": "unusedFn" },
    { "type": "remove_dependency", "package": "lodash", "location": "dependencies", "file": "package.json" }
  ],
  "total_fixed": 0,
  "skipped": 0,
  "exit_code": 0
}
```

In a `--dry-run` preview, `fixes[]` lists each evaluated fix, including planned edits and skipped entries (which carry `skip_reason`), `plan.files[].edits` holds the exact byte-range replacements for `fallow fix --plan <file>`, and `total_fixed` is `0` because Fallow writes no files during a preview.

## Combined output (`fallow` with no subcommand)

When running `fallow` with no subcommand (all analyses), the JSON output combines results from all enabled analyses:

```json
{
  "kind": "combined",
  "protocol_version": 1,
  "schema_version": 1,
  "type_aware": { "enabled": false, "version": null },
  "version": "4.1.0",
  "elapsed_ms": 45,
  "summary": { "by_rule": {} },
  "dead_code": { "schema_version": 1, "summary": { "by_rule": {} }, "findings": [] },
  "architecture": { "schema_version": 1, "summary": { "by_rule": {} }, "findings": [] },
  "duplication": { "schema_version": 1, "summary": { "by_rule": {} }, "findings": [] },
  "health": { "schema_version": 1, "summary": { "by_rule": {} }, "findings": [] }
}
```

Each section (`dead_code`, `architecture`, `duplication`, `health`) carries the `schema_version` of its standalone envelope. The root `schema_version` changes only when a root field changes.

Use `--only-analyses` or `--skip-analyses` to control which analyses are included in the combined output. The `dead_code` and `architecture` sections have separate findings and totals. Count each section once. Use `--only-analyses architecture` to select cycles, boundaries and policy violations. Use `--skip-analyses architecture` to omit them.

The report has a section only for an analysis that ran. `fallow audit` follows the same rule. `skipped` names each absent analysis: `dead-code`, `architecture`, `duplication` or `health`. A section with zero counts ran and found nothing. Do not read an absent section as zero findings. In a run without the dead-code report, `architecture` also holds the data of the shared analysis, for example `baseline` and `regression`.

For a combined run, set `FALLOW_COVERAGE` to the path of the Istanbul or raw V8 coverage data. If the checkout path differs, set `FALLOW_COVERAGE_ROOT` to the original absolute path. Only `fallow health` and `fallow audit` accept `--coverage` and `--coverage-root`.

Only `fallow health` accepts `--score`, `--trend` and `--save-snapshot`. A combined run rejects these flags with exit code 2.

- `fallow health --score` includes `health_score` in the JSON report.
- `fallow health --save-snapshot` saves the current metrics for future comparisons.
- `fallow health --trend` compares the current metrics with the latest saved snapshot and includes `health_score` and `health_trend`. When no saved snapshot exists, Fallow exits 0 and omits `health_trend`.

## Error output (exit code 2)

```json schema=ErrorOutput
{"protocol_version": 1, "schema_version": 1, "type_aware": {"enabled": false, "version": null}, "error": true, "message": "invalid config: unknown field 'detect'", "exit_code": 2}
```
