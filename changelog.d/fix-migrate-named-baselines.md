### Breaking

- **A v3 health baseline without function identities must be saved again.** Fallow 3 could save counts for each file without the function names. V4 cannot use such a file. Each command that reads it, also a bare `fallow` and `fallow audit`, exits with code 2. `fallow migrate v4` leaves the file unchanged and lists it as a required step. Migrate the config first. Then run `fallow health --save-baseline <path>` from the project root. The new baseline accepts all current findings, so review them first.

### Added

- **`fallow migrate v4 --baseline <path>` converts a baseline that the config does not name.** A command option, for example `fallow dead-code --baseline fallow-baseline.json`, can be the only place that names a baseline. The migration converted only the baselines in the config. Repeat the command for each file.
- **`fallow migrate v4` reminds you to check the scripts that read Fallow output.** A v4 JSON report has `findings[]`, not arrays such as `unused_exports[]`. A v4 baseline has its categories in a section for each analysis. A script with the v3 fields can find nothing and pass without a check. Each run now prints one note about this, with a link to the v4 shape. The exit code does not change.

### Fixed

- **The error for a v3 baseline prints a command that converts the file.** The error told you to run `fallow migrate v4`, but this command did not convert a baseline that only a command option names. The error now includes `--baseline` and the path. The note of the migration for these files gives the same command. It also finds the baselines of early Fallow 3 versions, which have no `kind` field.
