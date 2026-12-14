### Breaking

- **Fallow v4 exits with code 2 for an unknown rule name in `rules` or
  `overrides[].rules`.** Before you upgrade, check the warnings from v3.
  Correct each misspelled name or remove the obsolete rule. For example,
  replace `unused-filez` with `unused-files`. All existing aliases stay valid,
  including plural names. If a rule needs a newer version of Fallow, set
  `minimumVersion` to the first version that supports the rule and upgrade
  older runners. (Closes [#5336](https://github.com/fallow-rs/fallow/issues/5336))
