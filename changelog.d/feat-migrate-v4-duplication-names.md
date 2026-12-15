### Added

- **GitHub Action and GitLab template: `duplication` command and `findings` output.** `command: duplication` and `FALLOW_COMMAND: duplication` run the dupes command. The Action has a `findings` output with the value of `issues`. These are the version 4 names.
- **`fallow migrate v4` rewrites the remaining version 4 names in commands and CI files.** `fallow dupes` becomes `fallow duplication`, `--fail-on-issues` becomes `--fail-on-findings`, the Action input `command: dupes` and the GitLab variable `FALLOW_COMMAND: dupes` become `duplication`, and `steps.<id>.outputs.issues` of a Fallow Action step becomes `steps.<id>.outputs.findings`. The rewritten files work on fallow 3.59 and on version 4.

### Fixed

- **A narrowed run judges a migrated dead-code baseline correctly.** A run with an issue-type filter, such as `--unused-exports` or `--only-rules`, did not see the categories of a dead-code baseline in the version 4 format. The stale-baseline gate then failed on entries that the run did not check.
