### Fixed

- **`fallow migrate v4` keeps test files out of the duplication run after `fallow@3 migrate v4`.** Fallow 3.59 wrote `tests.ignore: false` in the duplication baseline, but it did not write the test patterns of v3 in the config. The second migration, which v4 asks for, then reported each clone in a test file as a new finding. The migration now adds these patterns to `duplication.ignore`, records the settings of the config in the baseline, and prints a note. It adds no patterns when the baseline accepts a clone in a test file.
- **`fallow migrate v4 --baseline <path>` reads a baseline with an empty section.** A `null` section before the section with data stopped the migration.
