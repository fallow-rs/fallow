### Added

- **`fallow audit` reports facts about each complexity finding that a change cleared.**
  A split into helpers always lowers the score of a function, so the score cannot
  show how a finding was cleared. The audit JSON and the review brief now have a
  `cleared_complexity` object. For each function in its `functions` list it gives the cognitive
  total of the function with its single-use helpers read inline, on the base and
  on the head revision, and the data coupling of each new helper: the parameter
  count, a write to an argument, a write to an outer binding and a status code
  return. `flat_total` is true when the head total is 90% or more of the base
  total. `coupled_helper` is true when a new helper has 4 or more parameters or
  one of the three coupling facts. The human output shows one line for each
  cleared finding that has a new helper and one of the two flags. These are
  facts and not findings: both flags are also true for refactors that reviewers
  keep. They do not change the verdict or the exit code, and SARIF and
  CodeClimate do not hold them. The parse cache version changes, so the first
  run after the upgrade parses every file again.
  (Closes [#5731](https://github.com/fallow-rs/fallow/issues/5731))
