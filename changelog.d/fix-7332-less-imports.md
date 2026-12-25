### Fixed

- **Resolve Less `@import` directives without extensions, with options, with variables, and with `optional`.**
  Less imports now use a dedicated `Less` lookup that tries `.less` and `.css` without Sass partials.
  Option lists such as `(reference)` and `(css)` are parsed, interpolated `@{var}` paths are skipped, and `(optional)` imports loaded by Less do not report `unresolved-import` when missing while still crediting existing targets.
  (Closes [#7332](https://github.com/fallow-rs/fallow/issues/7332))
