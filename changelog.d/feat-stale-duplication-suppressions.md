### Added

- **`fallow dupes` reports a `code-duplication` suppression that hides no clone as stale.** Before, a `fallow-ignore-next-line`, `fallow-ignore-file` or `fallow-ignore-start` marker for `code-duplication` was never stale. When the duplicated code changed, the marker stayed, and it then hid a new copy of the code without notice. Now `fallow dupes`, the bare `fallow` run and `fallow audit` list such a marker in `stale_suppressions`, with the severity of the `stale-suppressions` rule. At `error`, or with `--fail-on-issues`, the `dupes` command and the bare run fail. A marker is used when a clone would be reported at its place without the markers, also a near clone and a clone that only reaches into a range. `fallow suppressions` says that `fallow dupes` checks these markers.
  (Closes [#5406](https://github.com/fallow-rs/fallow/issues/5406))
  Thanks [@neumaennl](https://github.com/neumaennl) for the report.
