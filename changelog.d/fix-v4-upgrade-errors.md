### Fixed

- **The GitHub Action prints the CLI error when `fallow config show` fails to load the project config.** Before, `action/scripts/install.sh` dropped the JSON error envelope from `fallow config show` and reported only a generic message, hiding v4 config migration hints. The error annotation now includes the escaped CLI message.
- **The removed `--coverage` and `--coverage-root` errors on a run without a command now name `FALLOW_COVERAGE`, `health.coverage`, `FALLOW_COVERAGE_ROOT`, and `health.coverageRoot`, and end with a newline.** `fallow migrate v4` gives the same single-run options in its manual step.
