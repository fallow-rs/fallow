# `architecture`: Cycles, Boundaries and Policy Rules

Run `fallow architecture` for import cycles, boundaries and rule packs. Its JSON report has `kind: "architecture"` or `"architecture-grouped"`. Use `fallow report --from` to render a saved report.

The `dead-code` command excludes these findings. To check both sets of rules, run bare `fallow` or run both commands. Both commands read the `dead_code` baseline section. An unfiltered `dead-code --save-baseline` saves both sets of keys. The `architecture` command saves only the selected keys and does not enforce the stale baseline gate.

| Flag | Selects |
|---|---|
| `--only-rules cycles` | Circular dependencies, re-export cycles and package cycles |
| `--only-rules boundaries` | Boundary violations, boundary coverage and forbidden calls |
| `--only-rules policy-violation` | Rule-pack policy violations |
| `--file <PATH>` | Only report findings in these files |
| `--finding-id <ID>` | Only report the findings with these ids |

Supply one or more rule codes or groups. Repeat the option or use commas. Use `--skip-rules` to exclude rules. Without a rule list the command reports all enabled architecture rules. Use `--shared-state` for the separate inventory.

The boundary rules default to `error`, so a violation exits 1. They report nothing until the config has `boundaries`. Set `boundary-violation`, `boundary-coverage` or `boundary-call-violation` to `warn` in [`rules`](configuration.md) to report without a failure.

```json
{
  "kind": "architecture",
  "protocol_version": 1,
  "schema_version": 1,
  "type_aware": { "enabled": false, "version": null },
  "version": "4.0.0-rc.1",
  "elapsed_ms": 45,
  "total_findings": 1,
  "summary": { "by_rule": { "circular-dependency": 1 } },
  "findings": [
    {
      "rule": "circular-dependency",
      "finding_id": "dc1:circular-dependency:9fd2d414a2a9e611",
      "severity": "error",
      "location": { "path": "src/a.ts" },
      "actions": [],
      "details": { "files": ["src/a.ts", "src/b.ts"], "length": 2 }
    }
  ]
}
```

Use `analyze` with `kind: "architecture"` in MCP and Node.

With `--group-by`, each group shows its findings under one "Architecture" heading.

Bare `fallow --only-analyses architecture` runs the `dead-code` analysis and reports only these findings in the `architecture` section. Its JSON has no `dead_code` section. Bare `fallow --skip-analyses architecture` omits the `architecture` section. The `skipped` list names each absent analysis. The health score, the duplication section and the file that `--save-baseline` writes stay the same as in a run without the value. With `--skip-analyses architecture`, the regression counts follow the narrowed section. With `--only-analyses architecture`, `--fail-on-regression` cannot compare the counts and the run exits 2. Use `fallow architecture --fail-on-regression` for that check.

## Examples

```bash
# Before an edit: the rules that apply to the files
fallow guard src/ui/App.ts --format json --quiet

# After an edit: cycles, boundaries and policy rules
fallow architecture --format json --quiet

# Only import cycles on the changed files
fallow architecture --only-rules cycles --changed-since main --format json --quiet
```
