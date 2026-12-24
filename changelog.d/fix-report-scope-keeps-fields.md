### Fixed

- **`fallow report --changed-files` keeps the fields of each JSON row.** Clone
  groups and clone families keep their actions and fingerprints. A
  prop-drilling chain in the `health` section keeps its `finding_id`, and it
  stays under the same rule as in the `dead_code` section. A scope that
  contains every file does not change a row or a count, also for a report that
  `--top` cut.
- **The counts of a `fallow report --changed-files` report follow the rows that
  stay.** `unused_dependencies` includes the dev and optional dependencies. The
  severity counts, the mirrored directories, the `--group-by` duplication
  groups, the coverage gap counts, and the shallow directories now follow the
  file list. The verdict still describes the original run.
  (Closes [#7504](https://github.com/fallow-rs/fallow/issues/7504))
