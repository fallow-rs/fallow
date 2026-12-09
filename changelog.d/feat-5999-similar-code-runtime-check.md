### Added

- **`fallow similar-code review --check-runtime` calls functions with `behaviorally_equivalent: true` verdicts and compares their results.** The check reads recorded test inputs from an earlier `fallow mutation --record-args values` run in `<cache dir>/mutation/recorded-args.json`. It runs project code in fresh workers with a fixed clock and a fixed `Math.random` seed. When two stable results differ, the check runs a confirmation request with a second clock and seed before it reports `contradicted`. Both functions must be top-level exports that match `source_sha256`, declare the same parameter count, and share an input shape from the last 7 days. A module that does not load or a runner that cannot start gives `not-checked`. Each checked candidate receives an optional `runtime_check` field with status `contradicted`, `no-contradiction-found`, `unstable`, `timeout`, or `not-checked`. The check does not change verdicts, outcomes, exit codes, or the output without `--check-runtime`.
  (Closes [#5999](https://github.com/fallow-rs/fallow/issues/5999))

### Fixed

- **The recorded-args store reader refuses a symbolic link at `recorded-args.json` and treats it as empty.** This behavior also applies to `fallow mutation inspect --replay`. The replay comparison sorts the entries of an object with an own `$replay` key so objects that differ only in key order compare equal. This behavior also applies to mutation witnesses.
  (Refs [#5999](https://github.com/fallow-rs/fallow/issues/5999))
