### Fixed

- **The TypeScript preset of `eslint-plugin-import-x` now credits
  `eslint-import-resolver-typescript`.** The preset loads that resolver by
  name, in a flat config (`importX.flatConfigs.typescript`) and in
  `extends: ["plugin:import-x/typescript"]`. Fallow read only the resolvers in
  `settings`, so it reported the resolver as an unused dev dependency.
  (Closes [#8041](https://github.com/fallow-rs/fallow/issues/8041))
