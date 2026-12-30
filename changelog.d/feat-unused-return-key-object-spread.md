### Added

- **`unused-return-key` follows a returned object through an object spread.** For `const price = { net: 100, ...getTax(100) }`, a read of `price.tax` counts as a read of `tax` on the result of `getTax`.
  Fallow also follows an object that another function returns, when Fallow can see all callers of that function.
  A later property in the literal replaces the key with the same name.
  Any other use of the new object, for example as an argument or in JSX, still makes Fallow skip the function.
  (Closes [#7953](https://github.com/fallow-rs/fallow/issues/7953))
