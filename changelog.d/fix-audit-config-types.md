### Fixed

- **Audit catches types and members made unused by a config change.** Removing an entry point can now fail the new-only gate even when the source file itself did not change. (Closes [#7963](https://github.com/fallow-rs/fallow/issues/7963))
