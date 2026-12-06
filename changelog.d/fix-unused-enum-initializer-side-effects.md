### Fixed

- **`fallow fix` keeps enum declarations and members whose initializers can have runtime side effects.** Removing an unused exported `enum` now strips only the `export` keyword when any member initializer is not a side-effect-free constant expression, and unused enum member removal skips non-pure member initializers instead of dropping calls or property accesses at module load.
