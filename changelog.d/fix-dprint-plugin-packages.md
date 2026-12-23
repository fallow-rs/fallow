### Fixed

- **The packages that `dprint.json` loads are no longer unused dependencies.** The dprint formatter reads a plugin such as `./node_modules/@dprint/typescript/plugin.wasm` or `npm:@dprint/json` from the installed packages. Fallow did not read the config. A new built-in `dprint` plugin credits the packages of the `plugins` and `extends` entries. An entry with a version, such as `npm:@dprint/json@0.20.0`, credits nothing, because dprint downloads that version itself. (Closes [#7380](https://github.com/fallow-rs/fallow/issues/7380))
