### Fixed

- **SvelteKit and webpack aliases with `/*` now resolve.** Fallow did not match
  a `kit.alias` entry such as `'$content/*': '.velite/*'`, or a webpack
  `resolve.alias` entry such as `'@app/*': './src/*'`. Each import through the
  alias gave `unresolved-import`, and its target gave `unused-file`. When the
  alias points at a git-ignored generated folder that does not exist yet, the
  import now gives no finding, the same as a relative import. A missing file in
  a folder that git does not ignore is still reported.
  (Closes [#7233](https://github.com/fallow-rs/fallow/issues/7233))
