### Fixed

- **`fallow health --css` no longer flags cascade layers populated by `@import ... layer(...)` as unused.** In standard CSS stylesheets, named `@import` layer clauses (including quoted and `url(...)` imports, conditional clauses, dotted sublayers such as `layer(a.b)`, and chained local `@import` layer contexts) and nested `@layer` blocks now count as populating the target layer and its ancestor layers, while ordering declarations without a matching block or named import remain reported. (Closes [#6605](https://github.com/fallow-rs/fallow/issues/6605))
