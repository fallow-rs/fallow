### Fixed

- **`fallow dead-code` finds the tests and support files that AVA, Cucumber and Karma load.** Fallow reported these files as unused, for example `src/__tests__/a.js` in an AVA project. Fallow now reads all default test locations of AVA, and the options of AVA, Cucumber and Karma that name files or packages. A config file of a nested package also no longer hides the config in the root `package.json`, for example the `jest` key. (Closes [#7423](https://github.com/fallow-rs/fallow/issues/7423))
