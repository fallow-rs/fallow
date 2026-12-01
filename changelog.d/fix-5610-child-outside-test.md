### Fixed

- **Mutation reach selection keeps a test file that reaches a function only through a Node child process outside a test.**
  A child that a `before` hook starts, or a child that exits after its test, now gives its hits to the test file.
  A child that ends without its hits, for example after a signal, makes reach selection keep the file.
  ([#5610](https://github.com/fallow-rs/fallow/issues/5610))
