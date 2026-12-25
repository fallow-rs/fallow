### Fixed

- **`fallow fix --type-aware` no longer removes a declaration when an unresolved import can hide its use.** Before, a class method was removed when its only caller was in a workspace package that imported the package of the class before a build. The type checker did not resolve that import, so it did not see the call. Such a finding now has the edit blocker `unresolved-types` and is not auto-fixable. The finding and its status do not change. (Refs [#7364](https://github.com/fallow-rs/fallow/issues/7364))
