### Fixed

- The GitHub Action now prints the escaped CLI message when `fallow config show` cannot load the project config. Previously `action/scripts/install.sh` dropped the JSON error envelope and printed only a generic message.
- On a run without a command, the `--coverage` and `--coverage-root` removal errors now name `FALLOW_COVERAGE`, `health.coverage`, `FALLOW_COVERAGE_ROOT`, and `health.coverageRoot`. `fallow migrate v4` gives the same single-run options in its manual step.
- Raw CLI startup errors now end with a trailing newline.
