### Added

- **`fallow audit` reports edits of trusted proof files as a weakening signal.** A changed file that the `allowedFiles` of an enabled `proof-producer` or `gdp-proof-producer` rule match gives a `trusted-file-edited` signal in the `weakening` list of `fallow audit --brief`. The opt-in `--fail-on-weakening` gate and `audit.failOnWeakening` can fail the run on this kind. `all` and `true` now include it. This change bumps `REVIEW_BRIEF_SCHEMA_VERSION` to 18. ([#6069](https://github.com/fallow-rs/fallow/issues/6069))
