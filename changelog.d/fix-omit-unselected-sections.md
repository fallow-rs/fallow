### Breaking

- **The JSON of a bare run and of `fallow audit` has no section for an analysis that did not run.** `--only-analyses` and `--skip-analyses` treat dead code and architecture as two reports. In the 4.0.0 prereleases, a run with only one of them wrote the section of the other one, with zero counts. A script that read this zero passed without a check. The run omits the section and names the analysis in `skipped`. The audit report has this `skipped` list too. In an audit, the value `dead-code` still selects or skips both reports. A section with zero counts always means that the analysis ran. This applies to the full report and to `--summary` on the CLI, MCP and Node, to the `--lean` report of a bare run on the CLI, and to the CI inputs `only-analyses` and `skip-analyses`.

  Update a script that reads one of these reports:

  - In a run without the dead-code report, `architecture` has the data of the shared analysis, such as `baseline`, `regression` and `production`. Read this data from `architecture`, not from `dead_code`.
  - The stale baseline data of that run is in `baseline_staleness.architecture`, not in `baseline_staleness.dead_code`.
  - A run without the two reports names both `dead-code` and `architecture` in `skipped`.

  The gates, `summary.total_findings` and the exit code do not change.

### Fixed

- **MCP and Node state the production mode of the dead-code analysis.** The dead-code, architecture, combined and audit reports of MCP and Node did not write `production: true` for a production run. The CLI did. All three now write it. ([#7444](https://github.com/fallow-rs/fallow/issues/7444))
