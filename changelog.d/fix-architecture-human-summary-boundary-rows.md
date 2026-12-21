### Fixed

- **Human `--summary` now lists every category counted in `Total`.**
  Previously, `fallow architecture --summary`, `fallow dead-code --summary`, and
  combined `--summary` runs omitted `Boundary coverage`, `Boundary calls`,
  catalog, dependency override, directive, route, and enforced component health
  rows while counting them in `Total`. All counted categories now appear in the
  summary breakdown so the displayed rows match `Total`.
