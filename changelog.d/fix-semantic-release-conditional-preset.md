### Fixed

- **semantic-release: conditional plugins and preset packages count as used.**
  fallow reported the plugin in each branch of `flag ? "./a.mjs" : "b"` as an
  unused file or dependency. It also reported the
  `conventional-changelog-<preset>` package that
  `@semantic-release/commit-analyzer` and
  `@semantic-release/release-notes-generator` load for their `preset` option.
  A preset package that no config names is still reported.
  (Closes [#8098](https://github.com/fallow-rs/fallow/issues/8098))
