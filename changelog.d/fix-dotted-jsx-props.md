### Fixed

- **Dotted JSX tags such as `<Theme.Provider>` no longer hide `absent-component-prop` findings for unrelated components.** Fallow still skips components that can be used through the object.
  (Closes [#7948](https://github.com/fallow-rs/fallow/issues/7948))
