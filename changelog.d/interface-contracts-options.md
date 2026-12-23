### Breaking

- **MCP and Node reject an option that has no effect on the report.** Before, the call returned a full report, so a gate or a filter that did not run looked as if it passed. The call now fails with the error of the CLI, which already exits 2. A default value never causes this error.
  - `analyze` with kind `flags` rejects `fail_on_findings: true` and `findings_gate: false` (`failOnFindings` and `findingsGate` in Node).
  - The MCP tool `audit` with kind `decision-surface` rejects `findings_gate: false`.
  - `analyze` with kind `health` rejects `group` without `group_by` (`groupBy` in Node).
  - `audit` with kind `brief` rejects `only_analyses` and `skip_analyses` (`onlyAnalyses` and `skipAnalyses` in Node). A brief always reviews each analysis.
  - The Node function `audit` rejects `noPackageBaselines: true`, and `analyze` with kind `flags` rejects `diffFile`.
  - The Node function `guard` accepts only `files`, `root`, `configPath`, `allowRemoteExtends`, `noCache` and `threads`. The Node function `inspect` rejects `diffFile`, `changedSince`, `changedWorkspaces`, `explain`, `noBaseline` and `noPackageBaselines`.
