### Added

- **`fallow project info --workflow-paths` finds gaps in GitHub Actions path
  filters.** An event with a `paths` filter does not start its workflow for a
  change of only unselected files. The new section lists the files that the
  selected code imports at runtime and that the filter misses, with an
  importer of each file. It reports a filter only when the filter selects most
  of the imported files. A filter that selects only one folder is narrow on
  purpose, and the JSON output lists it in `skipped`. To accept a filter, put
  `# fallow-ignore-next-line workflow-path-gap` on the line before its `paths`
  key. The check is advisory and does not change an exit code
  ([#7871](https://github.com/fallow-rs/fallow/issues/7871)).
