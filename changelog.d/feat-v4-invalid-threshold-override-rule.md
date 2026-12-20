### Breaking

- **Health reports invalid threshold comments as findings.** The
  `invalid-threshold-override` rule defaults to `warn` in the `suppressions`
  group. Read `details.problem` in `findings` instead of
  `inline_threshold_override_problems`. An invalid comment does not change
  a threshold. (Closes [#6755](https://github.com/fallow-rs/fallow/issues/6755))
