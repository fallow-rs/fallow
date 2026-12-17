### Fixed

- **`fallow watch` and `fallow-lsp` now share one watched-config list that includes `.gitignore`, lockfiles, `tsconfig*`/`jsconfig*` variants, and default external plugin files.**
  Previously, `fallow watch` only matched `tsconfig.json` and five fallow config filenames, silently dropping edits to `tsconfig.base.json`, `tsconfig.app.json`, `jsconfig.json`, lockfiles, and `.fallow/plugins/` files, and `fallow-lsp` did not watch `.gitignore`.
  The graph cache resolver options hash also now includes discovered source symlink targets so retargeting a symlink invalidates a warm graph cache even when old and new targets have identical content.
  (Closes [#6768](https://github.com/fallow-rs/fallow/issues/6768))
