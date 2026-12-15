### Fixed

- **`css-broken-reference` no longer reports Tailwind v4 `@container` utilities as unresolved classes.** Fallow now recognizes `@container`, `@container-normal`, `@container-size`, and their `!` forms as Tailwind utilities in Tailwind projects. Authored `.container-*` class typos still produce findings. (Closes [#6620](https://github.com/fallow-rs/fallow/issues/6620))
