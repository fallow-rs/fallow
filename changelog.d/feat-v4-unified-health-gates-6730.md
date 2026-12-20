### Changed

- **Unified `fallow health` exit gates across all sections, `--top`, `--min-score`, and formats (#6730).**
  Displayed section flags (`--score`, `--trend`, `--file-scores`, `--hotspots`,
  `--ownership`, `--targets`, `--coverage-gaps`, `--shallow-directories`,
  `--type-coupling`), `--top`, and `--format` (including `--format badge`) select
  output only and no longer scope the gate. `--min-score` adds
  `health-min-score` without disabling `health-findings`. `gate_outcomes`
  reports the same verdict and `observed` count for every section and format,
  `--no-findings-gate` (`findings-gate: false` / `FALLOW_FINDINGS_GATE: "false"`)
  stands down only the default findings gate while keeping explicit gates
  active, `--report-only` keeps every gate advisory, `--fail-on-findings` and
  `--ci` also promote configured `warn` coverage-gap rules while keeping `off`
  rules inert, and failing runs with no displayed finding row name the failed
  gate, blocking count, and `fallow health --complexity` on stderr.
  `fallow migrate v4` flags affected view-only, badge, and `--min-score`
  invocations, adds `--no-findings-gate` / `findings-gate: false` /
  `FALLOW_FINDINGS_GATE: "false"` under `--preserve-v3-defaults`, emits manual
  review notes for `--css` without `--complexity` and for `--min-score` paired
  with warning promotion, and notes that gating Action/GitLab `health` steps
  fail only on blocking (`error`) findings (or blocking findings at or above
  `min-severity`) in v4 rather than every function above a threshold including
  `warn`.
