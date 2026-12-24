### Performance

- **`fallow dead-code` finds the public API of a monorepo faster.** Fallow
  lists the `index` files of the project once, not once for each public
  package. A warm run on a project with many packages used 4% fewer
  instructions.
  (Refs [#7066](https://github.com/fallow-rs/fallow/issues/7066))
