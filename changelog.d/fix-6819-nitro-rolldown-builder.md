### Fixed

- **`fallow dead-code` no longer reports the builder package of a Nitro 3 app as an unused dependency.** Nitro 3 loads its builder by name, so no module imports the package. The Nitro plugin now credits `rolldown` when nothing selects another builder.

  The plugin credits `rollup` or `@rspack/core` when the project selects that builder. It reads the `builder` option, the `--builder` flag and `NITRO_BUILDER` in package scripts. When fallow cannot read the `builder` option, it credits each of the three packages that the project declares.

  `rolldown` stays reportable when the app selects another builder, sets `builder: false`, or builds with Vite. It also stays reportable when the scripts only run `nitro serve` or `nitro start`. For a script such as `nitro build --dir packages/app`, the config in `packages/app` selects the builder. `nitropack` 2 does not change.
  (Closes [#6819](https://github.com/fallow-rs/fallow/issues/6819))
