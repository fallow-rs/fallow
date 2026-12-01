### Fixed

- Reach selection preserves visible return calls in expression-bodied arrow handlers.
  Frameworks such as Elysia can detect and await those calls during mutation testing.
  ([#5605](https://github.com/fallow-rs/fallow/issues/5605))
