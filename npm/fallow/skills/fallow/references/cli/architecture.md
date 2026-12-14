# `architecture`: Cycles, Boundaries and Policy Rules

Run `fallow architecture` for import cycles, boundaries and rule packs. Its JSON report has `kind: "architecture"` or `"architecture-grouped"`. Use `fallow report --from` to render a saved report.

The `dead-code` command excludes these findings. To check both sets of rules, run bare `fallow` or run both commands. Both commands read the `dead_code` baseline section. An unfiltered `dead-code --save-baseline` saves both sets of keys. The `architecture` command saves only the selected keys and does not enforce the stale baseline gate.

| Flag | Selects |
|---|---|
| `--cycles` | Circular dependencies, re-export cycles and package cycles |
| `--boundaries` | Boundary violations, boundary coverage and forbidden calls |
| `--policy` | Rule-pack policy violations |
| `--file <PATH>` | Only report findings in these files |
| `--finding-id <ID>` | Only report the findings with these ids |

Without a selection flag, the command reports every architecture issue type.

```json
{
  "kind": "architecture",
  "protocol_version": 1,
  "schema_version": 1,
  "type_aware": { "enabled": false, "version": null },
  "version": "3.58.0",
  "elapsed_ms": 45,
  "total_issues": 1,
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

The MCP tool is `check_architecture` and the Node binding is `detectArchitecture`.

With `--group-by`, each group shows its findings under one "Architecture" heading.

Bare `fallow --only architecture` runs the `dead-code` analysis and reports only these findings in the `architecture` section. Bare `fallow --skip architecture` removes them from the `architecture` section. The health score, the duplication section and the file that `--save-baseline` writes stay the same as in a run without the value. The regression counts follow the narrowed section.

## Examples

```bash
# Before an edit: the rules that apply to the files
fallow guard src/ui/App.ts --format json --quiet

# After an edit: cycles, boundaries and policy rules
fallow architecture --format json --quiet

# Only import cycles on the changed files
fallow architecture --cycles --changed-since main --format json --quiet
```
