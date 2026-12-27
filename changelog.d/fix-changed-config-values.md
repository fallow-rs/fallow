### Fixed

- **Mutated config objects keep their unchanged entries, loaders, and plugins.**
  When a script config mutates one property before returning or exporting the
  object, Fallow now resolves the unchanged keys and applied edits. This stops
  `fallow fix` from removing active loaders and plugins declared in mutated
  configs.
