### Fixed

- **`css-broken-reference` no longer treats Vue class-binding expressions as static class lists.** `scan_markup_class_tokens` now requires start-of-input or ASCII whitespace before `class` and `className`. Bound attributes such as `:class`, `v-bind:class`, `x-bind:class`, and `:root-class` no longer emit expression tokens such as `!disabled` as unresolved classes. Bound class attributes still mark the file dynamic for CSS reference analysis. Thanks [@DrJKL](https://github.com/DrJKL) for the report. (Closes [#5757](https://github.com/fallow-rs/fallow/issues/5757))
