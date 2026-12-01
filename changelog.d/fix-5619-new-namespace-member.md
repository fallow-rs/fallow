### Fixed

- **`fallow dead-code --unused-class-members` credits methods called on a new instance through a namespace import (`new ns.Class().method()`).**
  The credit also works when a local binding holds the instance (`const w = new ns.Class(); w.method()`), and through `export *` barrels.
  A parameter that shadows the namespace name gives no credit.
  The extraction cache version changes, so the first run after the upgrade parses every file again.
  Thanks [@Suneeth12](https://github.com/Suneeth12) for the fix.
  (Closes [#5619](https://github.com/fallow-rs/fallow/issues/5619))
