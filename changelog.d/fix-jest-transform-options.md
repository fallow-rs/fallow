### Fixed

- **`fallow dead-code` no longer reports the packages that the options of a Jest transformer name.** `fallow fix` removed them, and the tests then failed. For `transform: { "\\.js$": ["babel-jest", { presets: ["@babel/preset-env"] }] }`, the Jest plugin read `babel-jest` but not the options. It now credits the Babel presets and plugins of `babel-jest`, the SWC plugins and `@swc/helpers` of `@swc/jest`, and the `astTransformers` and the inline `babelConfig` of `ts-jest` and `jest-preset-angular`, also in `globals["ts-jest"]`. A local `astTransformers` file is a used file.
