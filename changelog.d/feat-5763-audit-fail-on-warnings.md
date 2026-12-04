### Added

- **`fallow audit --fail-on-warnings` fails the audit on a counted `warn` finding.** A team can keep its rules at `warn` so that whole-project runs stay advisory, and still gate a pull request on new findings.
  With the flag, or with `audit.failOnWarnings: true` in the config, a `warn` dead-code, complexity or clone-group finding that the active gate counts fails the audit with exit code 1. Under `gate: new-only` the gate counts the introduced findings. Under `gate: all` it counts every finding in the changed files.
  The JSON `verdict` and the `audit-verdict` entry of `gate_outcomes` are then `fail`, so the GitHub Action and the GitLab template fail the job without a new input. Each finding keeps its configured severity in JSON, SARIF and the annotations.
  Diff-risk findings, worsened complexity findings that the gate does not count, and advisory component-health warnings stay `warn`. To gate on new dead code only, use `fallow audit --only dead-code --fail-on-warnings`.
  `--no-fail-on-warnings` turns the config key off for one run. The MCP `audit` tool has a `fail_on_warnings` parameter.
  Without the flag and the key, the audit verdict does not change. `fallow audit` still ignores `--fail-on-issues` and `--ci`. (Closes [#5763](https://github.com/fallow-rs/fallow/issues/5763))
