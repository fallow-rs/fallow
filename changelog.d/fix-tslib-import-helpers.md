### Fixed

- **Credit `tslib` when a tsconfig sets `compilerOptions.importHelpers: true`.**
  The TypeScript plugin reads `importHelpers` through `extends` chains and same-package `references`.
  It credits `tslib` only when the merged value is `true`.
  A child config that sets `importHelpers: false` overrides an extended base config, so `tslib` stays reported as unused there. (Closes [#6630](https://github.com/fallow-rs/fallow/issues/6630))
