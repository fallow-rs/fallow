### Fixed

- **`fallow dead-code` no longer reports an `unresolved-import` for an existing
  file that an HTML page loads from the site root.** A page can load a file with
  an extension that Fallow does not parse, for example
  `<script type="module" src="/src/main.tsrx">`. A missing file is still
  reported. (Closes [#7391](https://github.com/fallow-rs/fallow/issues/7391))
