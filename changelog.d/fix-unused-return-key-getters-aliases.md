### Fixed

- **`unused-return-key` no longer reports a key that a getter, an inherited method or an import alias reads.** Fallow now skips a function in these cases:
  - A caller or a method invokes the value of a getter. The getter can return a function that reads each key through `this`.
  - A caller or a method invokes a method that the returned object does not define, such as `valueOf`.
  - An import alias, such as `import alias = points.makePoint`, names the function. `constant-parameter` now also skips such a function.

  (Closes [#8018](https://github.com/fallow-rs/fallow/issues/8018))
