### Fixed

- **`duplication --trace` rejects unsupported output formats before analysis.** Formats outside `human` and `json`, including `--ci` and `FALLOW_FORMAT`, now exit with code 2 before analysis runs. Combining `--ci` with `--format json` continues to succeed.
- **`setup ci-template` rejects unsupported explicit output formats and clarifies `--pretty`.** Explicit non-human formats now exit with code 2 before `--vendor` writes files. Standalone `--pretty` explains that the command outputs a YAML template.
- **`project impact` mutation subcommands emit structured JSON and reject unsupported formats.** `enable`, `disable`, `default`, and `reset` now emit structured JSON for `--format json`, including with `--quiet` and `--pretty`. Unsupported formats exit with code 2 before modifying state.
- **Singular grammar in `project info --affected-tests` human output.** A single matching test file now prints `1 test file reaches` instead of `1 test file reach`.
