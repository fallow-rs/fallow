### Added

- **Upgrade saved counts at a custom path.** Preview the changes with
  `fallow migrate v4 --regression-baseline ci/counts.json`. Add `--write`
  to apply them. The command keeps the counts from schema 1 and 2 files.
  The loader gives the migration command for each file.
