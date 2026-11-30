### Added

- **`fallow audit` marks the new copy of an introduced clone group.** In the JSON output, each instance of a clone group whose key the base does not have carries `added`. The value is `true` when the change added a line inside the instance. Each span in `clone_regions[].instances[]` carries the same mark. A consumer can now point a finding at the new copy, not at the old copy that comes first in path order. Each audit clone group also carries `effective_severity`, the `introduced-clone-group` severity after `overrides`. The GitHub Action audit summary now points each clone row at the new copy.
  (Closes [#5016](https://github.com/fallow-rs/fallow/issues/5016))
  Thanks [@cr101](https://github.com/cr101) for the report.

### Changed

- **`fallow audit --format sarif` grades clone results by the `introduced-clone-group` rule.** Before, each clone instance result had the level `warning`. Now a group that counts for the verdict takes the level of the rule: `error` or `warning`. Under the `new-only` gate, only an introduced group counts. In such a group, the new copy takes that level and the old copies take `note`. A group that does not count takes `note`. Each result lists the other copies of its group in `relatedLocations`, and its property bag carries `introduced` and `added`. Result locations and fingerprints do not change, so code scanning keeps each alert. Under `introduced-clone-group: error`, the new copy is an `error` alert, so the code scanning check of a pull request can fail on it. `fallow report --from` gives the same levels from a saved audit. `fallow dupes --format sarif` does not change.
