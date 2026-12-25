### Fixed

- **`fallow fix` keeps two statements apart when it removes the statement between them.** Before, in code without semicolons, a kept line that starts with `[`, `(` or a template literal could join the kept statement above it. The module then stopped with an error at load. The fix now writes a `;` in front of such a line. The check after each edit also refuses an edit that joins two kept top-level statements. (Closes [#7393](https://github.com/fallow-rs/fallow/issues/7393))
