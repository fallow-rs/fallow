### Changed

- **Unified `fallow health` exit gates across all sections, `--top`, `--min-score`, and formats (#6730).**
  Displayed section flags (`--score`, `--trend`, `--file-scores`, `--hotspots`,
  `--ownership`, `--targets`, `--coverage-gaps`, `--shallow-directories`,
  `--type-coupling`), `--top`, and `--format` (including `--format badge`) select
  output only and no longer scope the gate. `--min-score` adds
  `health-min-score` without disabling `health-findings`. `gate_outcomes`
  reports the same verdict and `observed` count for every section and format,
  `--report-only` keeps every gate advisory, `--fail-on-findings` and `--ci`
  also promote configured `warn` coverage-gap rules while keeping `off` rules
  inert, and failing runs with no displayed finding row name the failed gate,
  blocking count, and `fallow health --complexity` on stderr. `fallow migrate
  v4` flags affected view-only, badge, and `--min-score` invocations, emits
  manual review notes for `--css` without `--complexity` and for runs with
  other gates, and notes that gating Action/GitLab `health` steps fail only on
  blocking (`error`) findings in v4 rather than every function above a
  threshold including `warn`.
