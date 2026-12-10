### Fixed

- **`fallow security` no longer reports a call through a local binding that hides an import.** A catalogue row with an import provenance now checks the scope of the callee. A parameter, a local `const`, an inner function or a `catch` parameter with the name of the import gives no candidate. Before, `function run(go) { return go(next) }` gave a `react-router-open-redirect` candidate in a module that imports `redirect as go`. ([#6102](https://github.com/fallow-rs/fallow/issues/6102))
