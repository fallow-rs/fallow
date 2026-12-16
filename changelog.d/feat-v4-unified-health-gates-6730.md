### Changed

- **Unified `fallow health` exit gates across all sections, `--top`, and formats (#6730).**
  Displayed section flags (`--score`, `--trend`, `--file-scores`, `--hotspots`,
  `--ownership`, `--targets`, `--coverage-gaps`, `--shallow-directories`,
  `--type-coupling`), `--top`, and `--format` (including `--format badge`) select
  output only and no longer scope the gate. `gate_outcomes` reports the same
  verdict and `observed` count for every section and format, `--report-only` is
  the single advisory opt-out, `--fail-on-findings` and `--ci` also promote
  configured `warn` coverage-gap rules while keeping `off` rules inert, and
  failing runs with no displayed finding row name the failed gate, blocking
  count, and `fallow health --complexity` on stderr. `fallow migrate v4` flags
  affected view-only and badge invocations and adds `--report-only` /
  `report-only: true` / `FALLOW_REPORT_ONLY: "true"` under
  `--preserve-v3-defaults` when no other gate is set.
