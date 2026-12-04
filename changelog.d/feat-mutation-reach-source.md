### Changed

- **The `cache.reach_selection` object of the `fallow mutation` JSON report has the new field `source`.** The field tells where the reach selection mode comes from: `flag`, `config` or `default`. The report has this object only when the mode is not `off`, and `schema_version` stays `2`. The default of `--reach-selection` stays `off`, so `default` does not occur yet.
  (Refs [#5533](https://github.com/fallow-rs/fallow/issues/5533))
- **The GitHub Action turns the reach selection off for a pull request from a fork.** Such a run restores the mutation cache but never saves it, so the probes would cost time and the record would be lost. The Action passes `--reach-selection off` to the test-run wrapper and to the mutation run, when the installed CLI has the flag. The flag wins over `mutation.reachSelection` for that run only.
  (Refs [#5533](https://github.com/fallow-rs/fallow/issues/5533))
