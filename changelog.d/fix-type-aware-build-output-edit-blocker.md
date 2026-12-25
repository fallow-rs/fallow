### Fixed

- **`fallow fix --type-aware` no longer removes a method that another workspace package uses through its build output.** Before, a class method was removed when its only caller imported the built package, for example through `dist/index.d.ts`. The type checker linked the call to the build output and not to the source. Such a finding now has the edit blocker `build-output-types` and is not auto-fixable. The finding itself is still reported. (Refs [#7364](https://github.com/fallow-rs/fallow/issues/7364))
