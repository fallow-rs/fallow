### Added

- **Preview the upgrade to v4 with `fallow migrate v4`.** Review the config
  and baseline changes before you add `--write`. Use
  `--preserve-v3-defaults` to keep v3 rule defaults and security candidates. The command stops if a
  baseline lacks the identities that v4 needs. The command writes the
  baseline and config files in the v4 format, so v4 reads them with no second
  migration. Rule keys become the report codes of the rules. It also upgrades the regression file `fallow-regression.json`.
  Use `--regression-baseline <path>` to upgrade a regression file at another
  path. v3.59 reads the migrated baseline and regression files with the same
  report. The keys `audit.deadCodeBaseline`, `audit.healthBaseline` and
  `audit.dupesBaseline` move to `baselines`, so `fallow dead-code`,
  `fallow health`, `fallow dupes` and the bare run also use these files.
  The preview names each moved key.
