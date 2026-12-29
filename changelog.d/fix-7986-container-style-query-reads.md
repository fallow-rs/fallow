### Fixed

- **CSS container style queries now count as custom property reads.**
  `fallow health --css` inspects `@container` style query conditions (including
  declaration queries, boolean property checks, named containers, `not` / `and`
  / `or` combinators, range comparisons, and ASCII case-insensitive `STYLE(...)`
  queries) and credits the queried custom properties as referenced. Nested
  `var(--a, var(--b))` fallback variables are now traversed and credited without
  counting fallback colors toward `unique_colors`. Preprocessor stylesheets
  (`.scss` / `.less`) preserve bare declarations inside nested `@container`,
  `@media`, `@supports`, and `@layer` blocks and record `@container` style query
  reads at their original source lines. Tailwind v4 `@theme` tokens and
  `@property` registrations read only by container style queries are no longer
  reported as unused
  (Closes [#7986](https://github.com/fallow-rs/fallow/issues/7986)).
