### Fixed

- **`fallow fix` keeps enum declarations and members whose initializers can have runtime side effects.** Removing an unused exported `enum` now strips only the `export` keyword when any member initializer is not a side-effect-free constant expression, and unused enum member removal skips non-pure member initializers (as well as pure members still referenced by a retained initializer) instead of dropping calls or changing member bindings at module load.
