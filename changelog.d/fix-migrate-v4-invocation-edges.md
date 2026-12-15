### Added

- **`fallow audit`, `fallow config --resolved` and `fallow baselines prune` accept the version 4 analysis option names.** `--only-analyses` and `--skip-analyses` are aliases of `--only` and `--skip` of `audit` and `config`. `--only-analyses` is an alias of `--only` of `baselines prune`, and `duplication` is an alias of its `dupes` value.

### Fixed

- **`fallow migrate v4` no longer changes command text that is not a Fallow option.**
  - Words after a bare `--` are paths and stay as they are.
  - A command that starts from a variable, as in `$FALLOW dead-code --unused-files`, is listed for a change by hand.
  - In a workflow or a `.gitlab-ci.yml` file, text in a block scalar such as `name: |` and the inputs under `with:`, `env:`, `variables:` or `inputs:` stay as they are.
  - A YAML anchor that holds a Fallow command is listed, because other jobs share it.
  - The `--only` and `--skip` options of `audit`, `config` and `baselines prune` now get their version 4 names.
