### Added

- **The report of `fallow mutation --reach-selection` names the changed item that kept each test file.** The new `kept_by` list of `cache.reach_selection` gives the reason, the changed file and name, the module that reads the name (`via`), and the count of test files. It gives the first cause that the selection finds for each file. The human line names the top cause.
  (Refs [#5524](https://github.com/fallow-rs/fallow/issues/5524))
