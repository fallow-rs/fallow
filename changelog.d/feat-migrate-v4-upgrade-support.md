### Added

- **Preview the upgrade to v4 with `fallow migrate v4`.** Review the config
  and baseline changes before you add `--write`. Use
  `--preserve-v3-severities` to keep v3 rule defaults. The command stops if a
  baseline lacks the identities that v4 needs.
