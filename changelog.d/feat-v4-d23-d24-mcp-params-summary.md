### Breaking

- **MCP file parameters** ([#6798](https://github.com/fallow-rs/fallow/issues/6798)). Use `file` for one file and `files` for a list. Code Mode uses the same names.
  - For `inspect` with `kind: "impact-closure"`, replace `path` with `file`.
  - For `analyze` with `kind: "dead-code"` or `kind: "architecture"`, replace `file` with `files`.
  - For `project` with `view: "suppressions"`, replace `file` with `files`.
  - For `security` and for `similar_code` with `action: "find"`, replace `paths` with `files`.
  - For `project` with `view: "info"`, replace the `entry_points`, `files`, `plugins` and `boundaries` booleans with one list, for example `sections: ["files", "plugins"]`.
  - Mutation plans still accept files and directories in `paths`.
- **Summary reports** ([#6799](https://github.com/fallow-rs/fallow/issues/6799)). `--summary` now omits individual findings from JSON for the combined run, dead code, architecture, duplication, health, flags and audit. Security keeps its counts-only JSON. With `--group-by`, dead code, architecture, duplication and health show counts for each group. Use human or JSON output with this option. Other formats exit 2. Gates and exit codes still use all findings. Both migration modes remove the flag from reports that ignored it in 3.59, including human flags and audit reports and security reports in SARIF. MCP, Code Mode and Node accept `summary: true` on their analysis and audit calls. MCP security also accepts it. On health calls in MCP and Node, remove `summary: true` to keep the individual findings.
