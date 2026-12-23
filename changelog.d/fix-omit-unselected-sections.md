### Breaking

- **The JSON of a bare run and of `fallow audit` has no section for an analysis that did not run.** `--only-analyses` and `--skip-analyses` treat dead code and architecture as two reports. A run with only one of them still wrote the section of the other one, with zero counts. A script that read this zero passed without a check. The run now omits the section and names the analysis in `skipped`. The audit report gets this `skipped` list too. In an audit, the value `dead-code` still selects or skips both reports. A section with zero counts always means that the analysis ran. This applies to the full report, `--summary` and `--lean` on the CLI, MCP and Node, and to the CI inputs `only-analyses` and `skip-analyses`.

  Update a script that reads one of these reports:

  - In a run without the dead-code report, `architecture` now has the data of the shared analysis, such as `baseline`, `regression` and `production`. Read this data from `architecture`, not from `dead_code`.
  - The stale baseline data of that run is in `baseline_staleness.architecture`, not in `baseline_staleness.dead_code`.
  - A run without the two reports names both `dead-code` and `architecture` in `skipped`.

  The gates, `summary.total_findings` and the exit code do not change.
