### Security

- **The VS Code extension bundles minimatch 11.0.25.** Earlier 11.x versions
  can use a large amount of CPU time when they compile some glob patterns
  ([GHSA-p9q2-3w37-w9wr](https://github.com/advisories/GHSA-p9q2-3w37-w9wr)).
  The extension only matches globs that the fallow language server sends.
  (Closes [#8009](https://github.com/fallow-rs/fallow/issues/8009))
