### Fixed

- **`fallow migrate v4` now rewrites Fallow commands started with `bun`, `bun run`, and `yarn run`.** Previously `command_position` did not treat `bun`, `bun run`, or `yarn run` as package runners that execute dependency binaries, leaving commands such as `bun run fallow dupes`, `bun --bun fallow dupes`, `bun fallow dupes`, and `yarn run fallow dupes` unchanged with a manual-review note. (Closes [#7528](https://github.com/fallow-rs/fallow/issues/7528))
