### Fixed

- **`--trace-dependency` agrees with the report on credited names in `dependencies`.**
  The unused-dependency report keeps two kinds of names in `dependencies`
  that the trace reported as unused:
  - the tooling of an active plugin, with no config file or script reference;
  - an implicit dependency, such as `react-dom` or an `@types/` package.

  The trace now reports `"is_used": true` and a `tooling_credit`. The reason
  is `plugin-dependency` or `implicit-dependency`, and `config` names the
  manifest that lists the dependency.
  (Closes [#5250](https://github.com/fallow-rs/fallow/issues/5250))
