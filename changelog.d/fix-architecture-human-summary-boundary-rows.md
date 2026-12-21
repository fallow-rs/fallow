### Fixed

- **Human `--summary` now includes `Boundary coverage` and `Boundary calls` rows.**
  Previously, `fallow architecture --summary` and combined `--summary` runs
  omitted `boundary-coverage` and `boundary-call-violation` from the breakdown
  while counting them in `Total`. Both rows now appear in the architecture
  summary group so the displayed counts match `Total`.
