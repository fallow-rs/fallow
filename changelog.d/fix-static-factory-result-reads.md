### Fixed

- **`unused-class-member` counts a read directly on the result of a static
  factory.** Fallow reported `value` for `Store.create().value`,
  `(await Store.load()).value` and `const { value } = Store.create()`, although
  the program reads it. These reads now count, also for `ns.Store.create()` with
  a namespace import. A read on the promise of an `async` method does not count.
  (Refs [#7325](https://github.com/fallow-rs/fallow/issues/7325))
