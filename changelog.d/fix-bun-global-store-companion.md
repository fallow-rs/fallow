### Fixed

- **`fallow` finds its companions in the global store of Bun.** With `linker = "isolated"` and `globalStore = true`, `fallow` reported `fallow-type-aware` and `fallow-similar-code` as unavailable, also when the project had them at the same version. The launcher now takes them from the `node_modules` tree that started `fallow`, when they are in the same Bun store. (Closes [#7410](https://github.com/fallow-rs/fallow/issues/7410))
