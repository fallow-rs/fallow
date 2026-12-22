### Fixed

- **`fallow dead-code` no longer reports the builder package of a Nitro 3 app as an unused dependency.** Nitro 3 loads its builder by name, so no module imports the package. The Nitro plugin now credits `rolldown` when nothing selects another builder. It credits `rollup` or `@rspack/core` when the `builder` option, the `--builder` flag or `NITRO_BUILDER` in a package script selects that builder. When fallow cannot read the `builder` option, it credits each of the three packages that the project declares. `rolldown` stays reportable when the app selects another builder, sets `builder: false`, or builds with Vite. `nitropack` 2 does not change.
  (Closes [#6819](https://github.com/fallow-rs/fallow/issues/6819))
