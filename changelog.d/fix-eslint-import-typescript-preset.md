### Fixed

- **ESLint `import-x` and `import` TypeScript presets now credit
  `eslint-import-resolver-typescript`.** Using `importX.flatConfigs.typescript`,
  `importPlugin.flatConfigs.typescript`, or `extends: ["plugin:import-x/typescript"]`
  configures the TypeScript import resolver implicitly. Fallow previously
  credited that resolver only when listed in `settings`, so it was reported as
  an unused dev dependency.
  (Closes [#8041](https://github.com/fallow-rs/fallow/issues/8041))
