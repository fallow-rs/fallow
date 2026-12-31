### Fixed

- **`unused-dependency` no longer reports a package that a local
  `import.meta.resolve` helper resolves.** With
  `const resolvePackage = (name) => import.meta.resolve(name)`, the call
  `resolvePackage("pkg")` now credits `pkg`. The helper can be a function
  declaration, or a `const` with an arrow function or a function expression, and
  can use `import.meta.resolve` or `require.resolve`. Before, only a function
  declaration with `require.resolve` counted.
  (Closes [#8050](https://github.com/fallow-rs/fallow/issues/8050))
