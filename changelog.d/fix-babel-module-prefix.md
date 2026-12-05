### Fixed

- **`fallow dead-code` no longer reports a Babel preset or plugin named with `module:` as unused.** Babel loads `module:<name>` as the package `<name>`, with no `babel-preset-` or `babel-plugin-` prefix. Fallow added the prefix to unscoped names, so `presets: ["module:metro-react-native-babel-preset"]` (the `babel.config.js` of React Native apps created before 0.73) and `plugins: ["module:react-native-dotenv"]` left both packages reported as unused dev dependencies.
