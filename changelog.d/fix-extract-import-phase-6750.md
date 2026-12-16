### Fixed

- **Source imports no longer require a default export.** `import source` and
  `import.source()` keep the module in use without reading its exports.
  `import defer` and `import.defer()` track namespace members without counting
  the module as eager. Fallow rebuilds the parse and graph caches to apply
  these corrections.
  (Closes [#6750](https://github.com/fallow-rs/fallow/issues/6750))
